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

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn a_recording_is_told_by_the_end_of_its_name() {
        for (name, is) in [
            ("Weekly sync.M4A", true),
            ("a.b.mp3", true),
            ("m4a", false),
            ("notes.txt", false),
            ("talk.m4a.zip", false),
        ] {
            assert_eq!(named(name), is, "{name}");
        }
    }
}
