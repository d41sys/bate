//! Undo: the earlier content of a file that Bate's own engine changes with `write`, `edit` or
//! `apply_patch`, kept by the service before the change is made. The rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};

/// Most bytes of one file that are kept: a file over it is not changed by the engine's tools.
pub const MAX_FILE: u64 = 1 << 20;

/// Most bytes kept for one bot (or one project's notes): each copy counts its bytes and
/// `ENTRY` more. The oldest are dropped first.
pub const MAX_KEPT: u64 = 50 << 20;

/// What a copy counts besides its bytes, so a bot that creates many small files cannot make
/// the store grow without end.
pub const ENTRY: u64 = 512;

/// One file of an operation that is about to change files (`Event::Keep`): what it is now, and
/// what it is to be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub id: String,
    /// Full path of the file, with no link in it.
    pub path: String,
    /// Its bytes before, base64 on the wire; `None`: there is no file.
    #[serde(with = "bytes")]
    pub earlier: Option<Vec<u8>>,
    /// `digest` of what the change leaves; `None`: it removes the file.
    pub after: Option<String>,
}

/// A file's bytes, whatever they are, as base64 in a frame.
mod bytes {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(bytes: &Option<Vec<u8>>, to: S) -> Result<S::Ok, S::Error> {
        (bytes.as_deref().map(crate::base64::encode)).serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Vec<u8>>, D::Error> {
        Option::<String>::deserialize(from)?
            .map(|text| {
                crate::base64::decode(&text).ok_or_else(|| serde::de::Error::custom("not base64"))
            })
            .transpose()
    }
}

/// What became of one file of an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The file is as the change was to leave it.
    Done,
    /// The file is as it was.
    NotDone,
    /// Neither, or it cannot be told.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// The `Copy::id` it is about.
    pub id: String,
    pub state: State,
}

/// The name, beside the file, under which the copy `id`'s new content is written before it
/// takes the file's place: what a crash leaves behind under it can be removed.
pub fn staged_name(id: &str) -> String {
    format!(".bate-{id}")
}

/// SHA-256 of `bytes` as 64 lower-case hex digits: how the engine says what a change left,
/// and how the service sees that the file is still so.
pub fn digest(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_is_sha256_in_hex() {
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
