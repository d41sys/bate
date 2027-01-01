//! The pictures a bot makes in the chat (PROTOCOL.md, Pictures the bot makes): where they are
//! kept, and how a prompt says who can make one.

use serde::{Deserialize, Serialize};

/// The folder they are kept in, in the bot's own.
pub const DIR: &str = "pictures";

/// The biggest picture that is kept, in bytes of its file.
pub const MAX_BYTES: usize = 20 << 20;

/// The longest side of a picture that is kept, in pixels.
pub const MAX_SIDE: u32 = 8192;

/// The call a picture is shown by, whoever made it.
pub const TOOL: &str = "make_picture";

/// Who can make a picture in a turn, as the service found when it sent the prompt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Maker {
    /// Nobody: turned off, or not possible, and the bot is not told of it.
    #[default]
    Nobody,
    /// The provider, by its own tool.
    Provider,
    /// The model server, by the tool `make_picture` and the picture model named for it.
    Server,
    /// The model server could, but no picture model is named: the bot is told to say so.
    NoModel,
}

impl Maker {
    pub fn is_nobody(&self) -> bool {
        *self == Maker::Nobody
    }
}

/// The file name in `path` when it is the path of a picture a bot made, `pictures/<name>`.
pub fn name_of(path: &str) -> Option<&str> {
    let name = path.strip_prefix(DIR)?.strip_prefix('/')?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    (!name.is_empty() && name.len() <= 128 && !name.starts_with('.') && name.bytes().all(plain))
        .then_some(name)
}

/// The kind of picture `bytes` are, by what they begin with: its type and its file's ending.
pub fn kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_of_the_pictures_folder_has_a_name() {
        assert_eq!(name_of("pictures/picture-1.png"), Some("picture-1.png"));
        for path in [
            "pictures/",
            "pictures/../app.db",
            "pictures/a/b.png",
            "pictures/.hidden",
            "pictures/a\0.png",
            "/pictures/a.png",
            "picturesa.png",
            "attachments/a.png",
        ] {
            assert_eq!(name_of(path), None, "{path}");
        }
    }
}
