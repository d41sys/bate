//! Files for the bot (`upload.ts`): a file goes to the service in parts of base64 (PROTOCOL.md,
//! `attach`), one request at a time, each answered before the next is sent.

use crate::reveal;
use serde_json::{Value, json};
use std::path::Path;

/// Bytes per part: as base64 they stay well under the service's 1 MiB line.
pub const PART: usize = 512 * 1024;
/// The service's limit for one file; a larger one is not even read.
pub const MAX: u64 = 25 * 1024 * 1024;

/// The service's limit for the file `name`: a recording may be larger.
pub fn most(name: &str) -> u64 {
    if proto::recording::named(name) {
        proto::recording::MAX_BYTES
    } else {
        MAX
    }
}

/// The name the file at `path` is attached under.
pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned())
}

/// Whether the file at `path` can be attached under `name`, or why not. Nothing of it is read.
pub fn check(path: &Path, name: &str) -> Result<(), String> {
    let about = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if about.is_dir() {
        return Err("a folder cannot be attached, only files".to_owned());
    }
    if !about.is_file() {
        return Err("this is not a file".to_owned());
    }
    if about.len() > most(name) {
        return Err(format!("a file may be at most {} MiB", most(name) >> 20));
    }
    Ok(())
}

/// The name of a file as it is shown: on one line, with the characters marked that cannot be seen
/// or change the reading order.
pub fn shown(name: &str) -> String {
    let line = name.replace(['\n', '\r', '\t'], " ");
    reveal::mark_unseen(&line).unwrap_or(line)
}

/// Standard base64, padded.
pub fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let n = group
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= group.len() {
                out.push(char::from(SET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64, padded or not; `None` if `text` is not.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let pad = bytes.iter().rev().take_while(|&&b| b == b'=').count();
    if pad > 0 && (!bytes.len().is_multiple_of(4) || pad > 2) {
        return None;
    }
    let body = &bytes[..bytes.len() - pad];
    if body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut bits, mut held) = (0u32, 0u32);
    for &c in body {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    Some(out)
}

/// A file on its way: what is left to send, and the id the service gave it after its first part.
#[derive(Debug)]
pub struct Transfer {
    /// The id the window gave the file in its list.
    pub id: u64,
    pub name: String,
    bytes: Vec<u8>,
    at: usize,
    upload: Option<String>,
}

impl Transfer {
    pub fn new(id: u64, name: String, bytes: Vec<u8>) -> Transfer {
        Transfer {
            id,
            name,
            bytes,
            at: 0,
            upload: None,
        }
    }

    /// The service has the part that was sent, and says which upload it is.
    pub fn sent(&mut self, upload: Option<String>) {
        self.at += PART;
        if upload.is_some() {
            self.upload = upload;
        }
    }

    /// The fields of the next part, the first with the file's `name`, the others with the
    /// `upload` the first was answered with. The last part says so; an empty file is one empty part.
    pub fn part(&self, bot: &str) -> Value {
        let end = (self.at + PART).min(self.bytes.len());
        let mut fields = json!({
            "bot": bot,
            "data": base64(&self.bytes[self.at.min(end)..end]),
            "last": self.at + PART >= self.bytes.len(),
        });
        match &self.upload {
            Some(upload) => fields["upload"] = json!(upload),
            None => fields["name"] = json!(self.name),
        }
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_the_standard_padded_one() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(&[0xff, 0xef]), "/+8=");
    }

    #[test]
    fn a_file_goes_in_parts_the_first_named_the_rest_by_upload_and_the_last_says_so() {
        let mut t = Transfer::new(1, "log.txt".to_owned(), vec![7; PART + 3]);
        let first = t.part("b1");
        assert_eq!(first["name"], "log.txt");
        assert_eq!(first["last"], false);
        assert!(first.get("upload").is_none());
        t.sent(Some("u1".to_owned()));
        let second = t.part("b1");
        assert_eq!(second["upload"], "u1");
        assert!(second.get("name").is_none());
        assert_eq!(second["last"], true);
        assert_eq!(second["data"], base64(&[7; 3]));
    }
}
