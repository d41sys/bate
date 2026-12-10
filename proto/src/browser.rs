//! Named persistent browser profiles for bots.
//!
//! Each bot has an active browser profile (defaulting to [`DEFAULT_PROFILE`]). Profiles keep
//! cookies, local storage, and sign-ins isolated in separate directories under the service's
//! `browsers/` folder.

/// The default profile name, mapped to the bot's legacy `<APPD_HOME>/browsers/<bot>` folder.
pub const DEFAULT_PROFILE: &str = "default";

/// Canonical built-in profile presets shown in the UI in this order.
pub const PRESET_PROFILES: &[&str] = &[DEFAULT_PROFILE, "work", "personal", "dev"];

/// Maximum length in bytes of a normalized browser profile slug.
pub const MAX_PROFILE_LEN: usize = 32;

/// Validates and normalizes a browser profile slug to lowercase ASCII.
///
/// Allowed slugs match `[a-z0-9][a-z0-9_-]{0,31}` after ASCII lowercasing. Rejects empty strings,
/// path separators (`/`, `\`), parent traversal (`..`), NUL, control characters, whitespace, and
/// non-ASCII characters.
pub fn normalize_profile(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("`browserProfile` must not be empty".into());
    }
    if raw.len() > MAX_PROFILE_LEN {
        return Err(format!(
            "`browserProfile` must be at most {MAX_PROFILE_LEN} characters"
        ));
    }
    if raw.contains("..")
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return Err(
            "`browserProfile` must use only letters, digits, `-` and `_`, starting with a letter or digit"
                .into(),
        );
    }
    let slug = raw.to_ascii_lowercase();
    let bytes = slug.as_bytes();
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let rest_ok = bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !first_ok || !rest_ok {
        return Err(
            "`browserProfile` must use only letters, digits, `-` and `_`, starting with a letter or digit"
                .into(),
        );
    }
    Ok(slug)
}

/// Whether `slug` is one of the canonical built-in presets.
pub fn is_preset(slug: &str) -> bool {
    PRESET_PROFILES.contains(&slug)
}

/// Human-readable label for a profile slug.
pub fn label(slug: &str) -> String {
    match slug {
        "default" => "Default".into(),
        "work" => "Work".into(),
        "personal" => "Personal".into(),
        "dev" => "Dev".into(),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_profiles_normalize_to_lowercase_slugs() {
        for (raw, want) in [
            ("default", "default"),
            ("Default", "default"),
            ("WORK", "work"),
            ("Personal", "personal"),
            ("dev", "dev"),
            ("a", "a"),
            ("0", "0"),
            ("Client_A-1", "client_a-1"),
            (&"a".repeat(MAX_PROFILE_LEN), &"a".repeat(MAX_PROFILE_LEN)),
        ] {
            assert_eq!(normalize_profile(raw).as_deref(), Ok(want), "{raw}");
        }
        assert!(is_preset("default"));
        assert!(is_preset("work"));
        assert!(is_preset("personal"));
        assert!(is_preset("dev"));
        assert!(!is_preset("client_a-1"));
        assert_eq!(label("default"), "Default");
        assert_eq!(label("work"), "Work");
        assert_eq!(label("personal"), "Personal");
        assert_eq!(label("dev"), "Dev");
        assert_eq!(label("client-a"), "client-a");
    }

    #[test]
    fn traversal_separators_control_chars_and_bad_slugs_are_rejected() {
        let too_long = "a".repeat(MAX_PROFILE_LEN + 1);
        for bad in [
            "",
            " ",
            " work",
            "work ",
            "a b",
            ".",
            "..",
            "../escape",
            "work/../other",
            "a/b",
            "a\\b",
            "a\0b",
            "work\n",
            "work\t",
            "work\x1b",
            "-work",
            "_work",
            "work.1",
            "café",
            too_long.as_str(),
        ] {
            assert!(normalize_profile(bad).is_err(), "{bad:?}");
        }
    }
}
