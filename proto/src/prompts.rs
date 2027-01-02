//! The prompts a person saved to call up with a `/`.

use serde::{Deserialize, Serialize};

/// The most characters of a name.
pub const NAME: usize = 40;
/// The most characters of a text.
pub const TEXT: usize = 8000;
/// The most prompts that are kept.
pub const MOST: usize = 200;
/// Where the writing goes on once the text is in the message box.
pub const CURSOR: &str = "{cursor}";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPrompt {
    /// What is typed after the `/`, as [`name`] gives it.
    pub name: String,
    pub text: String,
}

/// A name as it is kept: small letters, with a `-` for each space, so that it can be typed as one
/// word after a `/`.
pub fn name(typed: &str) -> Result<String, String> {
    let words: Vec<&str> = typed.split_whitespace().collect();
    let name = words.join("-").to_lowercase();
    let name = name.strip_prefix('/').unwrap_or(&name);
    if name.is_empty() {
        return Err("Give it a name.".into());
    }
    if name.chars().count() > NAME {
        return Err(format!("A name has at most {NAME} characters."));
    }
    if name.contains(|c: char| c == '/' || c.is_control()) {
        return Err("A name cannot have a / in it.".into());
    }
    Ok(name.to_owned())
}

impl SavedPrompt {
    /// The text for the message box, and the byte in it where the writing goes on.
    pub fn filled(&self) -> (String, usize) {
        match self.text.split_once(CURSOR) {
            Some((before, after)) => (format!("{before}{after}"), before.len()),
            None => (self.text.clone(), self.text.len()),
        }
    }
}
