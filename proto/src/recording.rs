//! Which files are recordings, and how large one may be, for the window that attaches them, the
//! service that keeps them and the engine that listens to them (see "Recordings" in `PROTOCOL.md`).

/// The name endings of the recordings that are listened to.
pub const KINDS: [&str; 13] = [
    "m4a", "mp3", "wav", "mp4", "m4v", "aac", "aif", "aiff", "caf", "flac", "ogg", "oga", "opus",
];
/// The largest recording: some hours of speech, where another file has 25 MiB.
pub const MAX_BYTES: u64 = 200 << 20;

/// Whether a file of this name is a recording.
pub fn named(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ending)| KINDS.iter().any(|k| ending.eq_ignore_ascii_case(k)))
}

/// The name of a meeting that Bate recorded: `meeting-2026-11-30-214509.aac`, when it began.
pub fn meeting(date: &str, clock: &str) -> String {
    format!("meeting-{date}-{clock}.aac")
}

/// Whether `name` is of a meeting that Bate recorded: see [`meeting_of`].
pub fn is_meeting(name: &str) -> bool {
    meeting_of(name).is_some()
}

/// The recorded meeting that a file named `name` is a copy of: a name that [`meeting`] gives, with
/// or without the number `attach` puts before a name that is taken. Only such a file is deleted
/// for the person: no other attachment is.
pub fn meeting_of(name: &str) -> Option<&str> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = match name.split_once('-') {
        Some((n, rest)) if digits(n) && n.len() <= 3 => rest,
        _ => name,
    };
    let when = rest.strip_prefix("meeting-")?.strip_suffix(".aac")?;
    let parts: Vec<&str> = when.split('-').collect();
    let is_one = parts.iter().all(|p| digits(p)) && parts.iter().map(|p| p.len()).eq([4, 2, 2, 6]);
    is_one.then_some(rest)
}
