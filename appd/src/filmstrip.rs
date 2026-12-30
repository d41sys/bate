//! Bounded visual step audit filmstrip: validates image magic bytes, stores private 0600
//! thumbnails under `<bot_dir>/filmstrip/`, and enforces a 10 MiB per-bot oldest-first ring
//! buffer across SQLite metadata and on-disk files.

use std::fs;
use std::io::Read;
use std::path::Path;

use crate::download;
use crate::oauth;
use crate::store::{StepFrame, Store};
use crate::sys;

/// Maximum retained thumbnail bytes per bot (10 MiB).
pub const MAX_FILMSTRIP_BYTES: u64 = 10 << 20;
/// Maximum size of a single recorded thumbnail (512 KiB).
pub const MAX_FRAME_BYTES: usize = 512 * 1024;
const DIR: &str = "filmstrip";
const MAX_LABEL_CHARS: usize = 200;

/// Detects a supported image format from magic bytes, returning `(mime, extension)`.
pub fn detect_image_mime(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("image/png", "png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

/// Encodes `bytes` as standard padded base64.
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = oauth::base64url(bytes).replace('-', "+").replace('_', "/");
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

fn check_filename(filename: &str) -> Result<(), String> {
    if filename.is_empty()
        || filename.len() > 128
        || filename.starts_with('.')
        || filename.contains(['/', '\\', '\0'])
        || filename.contains("..")
        || !filename
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("invalid filmstrip filename".into());
    }
    Ok(())
}

fn clean_label(label: &str) -> Result<String, String> {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return Err("step frame label must not be empty".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("step frame label must not contain control characters".into());
    }
    Ok(trimmed.chars().take(MAX_LABEL_CHARS).collect())
}

/// A thumbnail written under `<bot_dir>/filmstrip/` whose row is not yet stored.
pub struct Staged {
    pub filename: String,
    pub mime: &'static str,
    pub sha256: String,
    pub bytes: u64,
}

/// Checks `bytes` and writes them privately into `<bot_dir>/filmstrip/`. Touches the disk only,
/// so a thread of its own can do it; [`commit`] then stores the row.
pub fn stage(bot_dir: &Path, bytes: &[u8]) -> Result<Staged, String> {
    if bytes.is_empty() {
        return Err("step frame payload must not be empty".into());
    }
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(format!("step frame exceeds {MAX_FRAME_BYTES} byte limit"));
    }
    let Some((mime, ext)) = detect_image_mime(bytes) else {
        return Err("unsupported image format (expected PNG, JPEG, or WebP)".into());
    };
    let filename = format!("sf_{}.{ext}", sys::random_hex(8));
    check_filename(&filename)?;
    let sha256 = download::hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    // The bot folder is not made here: a bot being deleted must not get its folder back.
    let root =
        proto::dir::Dir::open(bot_dir).map_err(|e| format!("cannot open bot directory: {e}"))?;
    let dir = root
        .subdir(DIR, true)
        .map_err(|e| format!("cannot open filmstrip directory: {e}"))?;
    dir.put(&filename, bytes, Some(0o600))
        .map_err(|e| format!("cannot write step frame: {e}"))?;
    Ok(Staged {
        filename,
        mime,
        sha256,
        bytes: bytes.len() as u64,
    })
}

/// Longest edges tried, in order, when a picture is over [`MAX_FRAME_BYTES`].
const SHRINK_EDGES: [u32; 4] = [1600, 1280, 960, 640];

/// `bytes` as a picture of at most [`MAX_FRAME_BYTES`]: unchanged if it fits, else scaled down
/// by the system's `sips` into a JPEG with a shorter longest edge until it fits. `None` when it
/// cannot be made to fit. Waits for a process: call it on a thread of its own.
pub fn fit(bytes: Vec<u8>) -> Option<Vec<u8>> {
    fit_in(bytes, MAX_FRAME_BYTES, &SHRINK_EDGES)
}

/// As [`fit`], for a picture of at most `most` bytes, with the longest `edges` to try.
pub fn fit_in(bytes: Vec<u8>, most: usize, edges: &[u32]) -> Option<Vec<u8>> {
    if bytes.len() <= most {
        return Some(bytes);
    }
    let (_, ext) = detect_image_mime(&bytes)?;
    let work = std::env::temp_dir().join(format!("appd-shrink-{}", sys::random_hex(8)));
    sys::create_private_dir(&work).ok()?;
    let shrunk = shrink(&work, ext, &bytes, most, edges);
    let _ = fs::remove_dir_all(&work);
    shrunk
}

/// Runs `sips` in `work` on `bytes` for each of `edges` until the JPEG has at most `most` bytes.
fn shrink(work: &Path, ext: &str, bytes: &[u8], most: usize, edges: &[u32]) -> Option<Vec<u8>> {
    let (from, to) = (work.join(format!("in.{ext}")), work.join("out.jpg"));
    fs::write(&from, bytes).ok()?;
    edges.iter().find_map(|edge| {
        let status = {
            let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
            std::process::Command::new("/usr/bin/sips")
                .args(["-Z", &edge.to_string(), "-s", "format", "jpeg"])
                .args(["-s", "formatOptions", "70"])
                .arg(&from)
                .arg("--out")
                .arg(&to)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .ok()?
        };
        let out = fs::read(&to).ok().filter(|_| status.success())?;
        (out.len() <= most && detect_image_mime(&out).is_some()).then_some(out)
    })
}

/// Removes staged or evicted frame files from `<bot_dir>/filmstrip/`.
pub fn remove_files(bot_dir: &Path, filenames: &[String]) {
    let Ok(root) = proto::dir::Dir::open(bot_dir) else {
        return;
    };
    let Ok(dir) = root.subdir(DIR, false) else {
        return;
    };
    for name in filenames {
        if check_filename(name).is_ok() {
            let _ = dir.remove(name);
        }
    }
}

/// Stores the row of a staged frame and drops the oldest rows of `bot` until at most
/// `max_bytes` are kept. Returns the frame and the files of the evicted rows. The caller removes
/// the evicted files, and the staged file when this fails, with [`remove_files`].
#[allow(clippy::too_many_arguments)]
pub fn commit(
    store: &Store,
    bot: &str,
    conversation: Option<&str>,
    routine_id: Option<&str>,
    step_index: u32,
    label: &str,
    staged: &Staged,
    now: u64,
    max_bytes: u64,
) -> Result<(StepFrame, Vec<String>), String> {
    if staged.bytes > max_bytes {
        return Err("step frame exceeds filmstrip capacity".into());
    }
    let label = clean_label(label)?;
    let id = staged
        .filename
        .split('.')
        .next()
        .unwrap_or_default()
        .to_owned();
    let frame = StepFrame {
        id,
        conversation: conversation.map(str::to_owned),
        routine_id: routine_id.map(str::to_owned),
        step_index,
        label,
        mime: staged.mime.to_owned(),
        bytes: staged.bytes,
        sha256: staged.sha256.clone(),
        at_ms: now,
    };
    if let Err(e) = store.insert_step_frame(bot, &frame, &staged.filename) {
        return Err(format!("cannot store step frame: {e}"));
    }
    let evicted = store
        .prune_step_frames(bot, max_bytes)
        .map_err(|e| format!("cannot prune step frames: {e}"))?;
    Ok((frame, evicted))
}

/// Reads bounded thumbnail bytes for `filename` strictly inside `<bot_dir>/filmstrip/`.
pub fn read_frame_bytes(bot_dir: &Path, filename: &str) -> Result<Vec<u8>, String> {
    check_filename(filename)?;
    let root = proto::dir::Dir::open(bot_dir).map_err(|_| "step frame not found".to_owned())?;
    let dir = root
        .subdir(DIR, false)
        .map_err(|_| "step frame not found".to_owned())?;
    let Some(file) = dir
        .read(filename)
        .map_err(|_| "cannot read step frame".to_owned())?
    else {
        return Err("step frame not found".into());
    };
    let mut out = Vec::new();
    file.take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| "cannot read step frame".to_owned())?;
    if out.len() > MAX_FRAME_BYTES {
        return Err("step frame exceeds maximum size".into());
    }
    Ok(out)
}

/// Removes `<bot_dir>/filmstrip/` cleanly when a bot is deleted.
pub fn remove_all(bot_dir: &Path) {
    let path = bot_dir.join(DIR);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            let _ = fs::remove_file(&path);
        } else if meta.is_dir() {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// Records one thumbnail in `bot`'s filmstrip using the default [`MAX_FILMSTRIP_BYTES`] cap.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        store: &Store,
        bot_dir: &Path,
        bot: &str,
        conversation: Option<&str>,
        routine_id: Option<&str>,
        step_index: u32,
        label: &str,
        mime: &str,
        bytes: &[u8],
        now: u64,
    ) -> Result<StepFrame, String> {
        record_with_cap(
            store,
            bot_dir,
            bot,
            conversation,
            routine_id,
            step_index,
            label,
            mime,
            bytes,
            now,
            MAX_FILMSTRIP_BYTES,
        )
    }

    /// Records one thumbnail in `bot`'s filmstrip and evicts oldest frames until total retained bytes
    /// for `bot` are at most `max_bytes`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_with_cap(
        store: &Store,
        bot_dir: &Path,
        bot: &str,
        conversation: Option<&str>,
        routine_id: Option<&str>,
        step_index: u32,
        label: &str,
        mime: &str,
        bytes: &[u8],
        now: u64,
        max_bytes: u64,
    ) -> Result<StepFrame, String> {
        if bytes.len() as u64 > max_bytes && bytes.len() <= MAX_FRAME_BYTES {
            return Err("step frame exceeds filmstrip capacity".into());
        }
        fs::create_dir_all(bot_dir).unwrap();
        let staged = stage(bot_dir, bytes)?;
        if staged.mime != mime {
            remove_files(bot_dir, std::slice::from_ref(&staged.filename));
            return Err(format!(
                "step frame MIME `{mime}` does not match image bytes (`{}`)",
                staged.mime
            ));
        }
        match commit(
            store,
            bot,
            conversation,
            routine_id,
            step_index,
            label,
            &staged,
            now,
            max_bytes,
        ) {
            Ok((frame, evicted)) => {
                remove_files(bot_dir, &evicted);
                Ok(frame)
            }
            Err(e) => {
                remove_files(bot_dir, std::slice::from_ref(&staged.filename));
                Err(e)
            }
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("appd-filmstrip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png_bytes(total_len: usize) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        out.resize(total_len.max(out.len()), 0x42);
        out
    }

    fn jpeg_bytes(total_len: usize) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0];
        out.resize(total_len.max(out.len()), 0x24);
        out
    }

    fn webp_bytes(total_len: usize) -> Vec<u8> {
        let mut out = b"RIFF\x00\x00\x00\x00WEBP".to_vec();
        out.resize(total_len.max(out.len()), 0x11);
        out
    }

    /// A real PNG of `side` by `side` points of noise, which no format makes much smaller, its
    /// lines stored as they are.
    fn noise(side: u32) -> Vec<u8> {
        let mut seed = 0x2545_f491_u32;
        let mut lines = Vec::new();
        for _ in 0..side {
            lines.push(0);
            lines.extend((0..side * 3).map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            }));
        }
        let mut data = vec![0x78, 0x01];
        let mut blocks = lines.chunks(65_535).peekable();
        while let Some(block) = blocks.next() {
            let size = block.len() as u16;
            data.push(u8::from(blocks.peek().is_none()));
            data.extend(size.to_le_bytes());
            data.extend((!size).to_le_bytes());
            data.extend(block);
        }
        let (mut a, mut b) = (1_u32, 0_u32);
        for byte in &lines {
            a = (a + u32::from(*byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        data.extend((b << 16 | a).to_be_bytes());
        let mut head = [side.to_be_bytes(), side.to_be_bytes()].concat();
        head.extend([8, 2, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for (name, body) in [(b"IHDR", head), (b"IDAT", data), (b"IEND", Vec::new())] {
            let named = [name.as_slice(), &body].concat();
            let mut sum = u32::MAX;
            for byte in &named {
                sum ^= u32::from(*byte);
                for _ in 0..8 {
                    sum = (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg());
                }
            }
            png.extend((body.len() as u32).to_be_bytes());
            png.extend(named);
            png.extend((!sum).to_be_bytes());
        }
        png
    }

    #[test]
    fn a_picture_that_is_too_big_becomes_a_jpeg_that_fits() {
        let big = noise(400);
        let most = 60 * 1024;
        assert!(big.len() > 7 * most);
        // The first size asked for is still too big: the next one is tried.
        let small = fit_in(big.clone(), most, &[400, 100]).expect("made smaller");
        assert_eq!(detect_image_mime(&small), Some(("image/jpeg", "jpg")));
        assert!(small.len() <= most, "{} bytes", small.len());
        assert_eq!(fit_in(big.clone(), big.len(), &[100]), Some(big.clone()));
        assert_eq!(fit_in(big, 100, &[400]), None, "no size of it fits");
    }

    #[test]
    fn detects_png_jpeg_webp_and_rejects_other_bytes() {
        assert_eq!(
            detect_image_mime(&png_bytes(16)),
            Some(("image/png", "png"))
        );
        assert_eq!(
            detect_image_mime(&jpeg_bytes(16)),
            Some(("image/jpeg", "jpg"))
        );
        assert_eq!(
            detect_image_mime(&webp_bytes(16)),
            Some(("image/webp", "webp"))
        );
        let bad: &[&[u8]] = &[
            b"",
            b"\x89PNG",
            b"GIF89a......",
            b"RIFF\x00\x00\x00\x00WAVE",
            b"<svg></svg>",
            b"not an image",
        ];
        for bytes in bad {
            assert_eq!(detect_image_mime(bytes), None, "{bytes:?}");
        }
    }

    #[test]
    fn records_and_reads_valid_frames_and_rejects_mismatch_invalid_and_oversize() {
        let root = temp_dir("valid");
        let store = Store::open(&root.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        let bot_dir = root.join("bots/b1");

        let long_label = format!("  {}  ", "x".repeat(MAX_LABEL_CHARS + 25));
        let png = png_bytes(32);
        let f_png = record(
            &store,
            &bot_dir,
            "b1",
            Some("c1"),
            Some("r1"),
            2,
            &long_label,
            "image/png",
            &png,
            100,
        )
        .unwrap();
        assert_eq!(f_png.mime, "image/png");
        assert_eq!(f_png.bytes, 32);
        assert_eq!(f_png.step_index, 2);
        assert_eq!(f_png.label.chars().count(), MAX_LABEL_CHARS);
        assert_eq!(f_png.sha256.len(), 64);

        let jpg = jpeg_bytes(24);
        let f_jpg = record(
            &store,
            &bot_dir,
            "b1",
            Some("c1"),
            None,
            3,
            "JPEG step",
            "image/jpeg",
            &jpg,
            200,
        )
        .unwrap();
        assert_eq!(f_jpg.mime, "image/jpeg");

        let webp = webp_bytes(28);
        let f_webp = record(
            &store,
            &bot_dir,
            "b1",
            None,
            Some("r1"),
            4,
            "WebP step",
            "image/webp",
            &webp,
            300,
        )
        .unwrap();
        assert_eq!(f_webp.mime, "image/webp");

        let (_, png_name) = store.step_frame_file("b1", &f_png.id).unwrap().unwrap();
        let (_, jpg_name) = store.step_frame_file("b1", &f_jpg.id).unwrap().unwrap();
        let (_, webp_name) = store.step_frame_file("b1", &f_webp.id).unwrap().unwrap();
        assert_eq!(read_frame_bytes(&bot_dir, &png_name).unwrap(), png);
        assert_eq!(read_frame_bytes(&bot_dir, &jpg_name).unwrap(), jpg);
        assert_eq!(read_frame_bytes(&bot_dir, &webp_name).unwrap(), webp);
        assert_eq!(proto::base64::decode(&encode_base64(&png)).unwrap(), png);

        let dir_mode = fs::metadata(bot_dir.join(DIR))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = fs::metadata(bot_dir.join(DIR).join(&png_name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);

        // MIME mismatch, invalid magic bytes, empty payload, oversize payload, and bad labels fail.
        assert!(
            record(
                &store,
                &bot_dir,
                "b1",
                None,
                None,
                0,
                "bad mime",
                "image/jpeg",
                &png,
                400,
            )
            .is_err()
        );
        assert!(
            record(
                &store,
                &bot_dir,
                "b1",
                None,
                None,
                0,
                "bad magic",
                "image/png",
                b"plain text",
                401,
            )
            .is_err()
        );
        assert!(
            record(
                &store,
                &bot_dir,
                "b1",
                None,
                None,
                0,
                "empty",
                "image/png",
                b"",
                402,
            )
            .is_err()
        );
        let too_big = png_bytes(MAX_FRAME_BYTES + 1);
        assert!(
            record(
                &store,
                &bot_dir,
                "b1",
                None,
                None,
                0,
                "oversize",
                "image/png",
                &too_big,
                403,
            )
            .is_err()
        );
        assert!(
            record(
                &store,
                &bot_dir,
                "b1",
                None,
                None,
                0,
                "   ",
                "image/png",
                &png,
                404,
            )
            .is_err()
        );
        assert!(
            record(
                &store,
                &bot_dir,
                "b1",
                None,
                None,
                0,
                "step\x07",
                "image/png",
                &png,
                405,
            )
            .is_err()
        );

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ring_buffer_evicts_oldest_from_db_and_disk() {
        let root = temp_dir("ring");
        let store = Store::open(&root.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        store.create_bot("b2", "Bo", 1).unwrap();
        let b1_dir = root.join("bots/b1");
        let b2_dir = root.join("bots/b2");

        let chunk = png_bytes(40);
        let cap = 100;
        let other = record_with_cap(
            &store,
            &b2_dir,
            "b2",
            None,
            None,
            0,
            "other bot",
            "image/png",
            &chunk,
            5,
            cap,
        )
        .unwrap();
        let f1 = record_with_cap(
            &store,
            &b1_dir,
            "b1",
            None,
            None,
            0,
            "step 1",
            "image/png",
            &chunk,
            10,
            cap,
        )
        .unwrap();
        let (_, f1_name) = store.step_frame_file("b1", &f1.id).unwrap().unwrap();
        assert!(b1_dir.join(DIR).join(&f1_name).exists());

        let f2 = record_with_cap(
            &store,
            &b1_dir,
            "b1",
            None,
            None,
            1,
            "step 2",
            "image/png",
            &chunk,
            20,
            cap,
        )
        .unwrap();
        let f3 = record_with_cap(
            &store,
            &b1_dir,
            "b1",
            None,
            None,
            2,
            "step 3",
            "image/png",
            &chunk,
            30,
            cap,
        )
        .unwrap();

        let retained = store.list_step_frames("b1", None, None, 50).unwrap();
        assert_eq!(
            retained.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            [f3.id.as_str(), f2.id.as_str()]
        );
        let retained_bytes: u64 = retained.iter().map(|f| f.bytes).sum();
        assert!(retained_bytes <= cap);
        assert!(store.step_frame_file("b1", &f1.id).unwrap().is_none());
        assert!(!b1_dir.join(DIR).join(&f1_name).exists());

        // Another bot's frames remain untouched.
        assert!(store.step_frame_file("b2", &other.id).unwrap().is_some());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn rejects_path_traversal_filenames_and_remove_all_cleans_disk() {
        let root = temp_dir("traversal");
        let store = Store::open(&root.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        let bot_dir = root.join("bots/b1");

        let frame = record(
            &store,
            &bot_dir,
            "b1",
            None,
            None,
            0,
            "valid",
            "image/png",
            &png_bytes(20),
            10,
        )
        .unwrap();
        let (_, filename) = store.step_frame_file("b1", &frame.id).unwrap().unwrap();
        assert!(read_frame_bytes(&bot_dir, &filename).is_ok());

        for bad in [
            "",
            ".secret",
            "../secret.png",
            "a/b.png",
            "a\\b.png",
            "sf\0.png",
            "a..b.png",
        ] {
            assert!(read_frame_bytes(&bot_dir, bad).is_err(), "{bad:?}");
        }

        assert!(bot_dir.join(DIR).exists());
        remove_all(&bot_dir);
        assert!(!bot_dir.join(DIR).exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
