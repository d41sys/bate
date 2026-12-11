//! What a desktop `key_chord` may press, on every platform: the engine checks it before it
//! asks the person, the helper's request parser again before it acts.

/// The key's name as the helper knows it (`return`, `f5`, `p`), or why it is not one.
pub fn key_name(raw: &str) -> Result<String, String> {
    if raw.chars().any(char::is_control) {
        return Err("`key` cannot contain control characters".into());
    }
    let normalized = raw.trim().to_ascii_lowercase();
    if is_valid_key(&normalized) {
        Ok(normalized)
    } else {
        Err(format!("`{raw}` is not a supported key"))
    }
}

/// Refuses a shortcut the system acts on whichever app has the focus: the app switcher,
/// Spotlight, quitting, Force Quit, locking the screen, screen captures. `key` is a
/// [`key_name`]; `command` and `shift` say whether those modifiers are held.
pub fn system_chord(key: &str, command: bool, shift: bool) -> Result<(), String> {
    let system = command
        && (matches!(key, "space" | "tab" | "q" | "escape" | "esc")
            || shift && matches!(key, "3" | "4" | "5" | "6"));
    match system {
        true => Err("that shortcut is the system's, not the app's: it may not be pressed".into()),
        false => Ok(()),
    }
}

fn is_valid_key(key: &str) -> bool {
    matches!(
        key,
        "return"
            | "enter"
            | "tab"
            | "space"
            | "escape"
            | "esc"
            | "delete"
            | "backspace"
            | "forward_delete"
            | "up"
            | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "page_up"
            | "page_down"
            | "f1"
            | "f2"
            | "f3"
            | "f4"
            | "f5"
            | "f6"
            | "f7"
            | "f8"
            | "f9"
            | "f10"
            | "f11"
            | "f12"
    ) || (key.len() == 1
        && matches!(
            key.as_bytes()[0],
            b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'='
                | b'['
                | b']'
                | b';'
                | b'\''
                | b','
                | b'.'
                | b'/'
                | b'\\'
                | b'`'
        ))
}

/// Highest element number a window's tree lists.
pub const MAX_ELEMENT: u32 = 10_000;

/// An element number as `look` lists them, or why not.
pub fn element(element: u32) -> Result<(), String> {
    match element {
        1..=MAX_ELEMENT => Ok(()),
        _ => Err("`element` must be the number of an element that `look` listed".into()),
    }
}
