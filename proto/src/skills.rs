//! Skills: folders with a `SKILL.md` that tell a bot how to do a kind of task. Installed per
//! bot under `skills/<name>/` in its folder. The rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};

/// The folder in a bot's folder that holds its skills.
pub const DIR: &str = "skills";
/// The file every skill has: a front matter with `name` and `description`, then instructions.
pub const FILE: &str = "SKILL.md";
/// Most characters of a description (the model sees every skill's description every turn).
pub const MAX_DESCRIPTION: usize = 1024;
/// Most characters of an `author`.
pub const MAX_AUTHOR: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    /// 1 to 64 of a-z, 0-9 and `-`: also the skill's folder name.
    pub name: String,
    /// When to use it, on one line.
    pub description: String,
    /// Who says they made it: a claim in the file, which nothing checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

/// Reads the front matter of a `SKILL.md`: the lines between a first line `---` and the next
/// `---`, as `key: value`. Only `name`, `description` and `author` are used.
// shortcut: one-line values only (no YAML block or quoted multi-line strings); use a YAML
// parser when a real skill needs them.
pub fn parse(text: &str) -> Result<Skill, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Err(format!("{FILE} must start with a `---` line"));
    }
    let (mut name, mut description, mut author, mut closed) = (None, None, None, false);
    for line in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = unquote(value);
        match key.trim() {
            "name" => name = Some(value.to_owned()),
            "description" => description = Some(value.to_owned()),
            "author" => author = Some(value.to_owned()),
            _ => {}
        }
    }
    if !closed {
        return Err(format!(
            "the front matter of {FILE} has no closing `---` line"
        ));
    }
    let name = name.ok_or(format!("{FILE} has no `name`"))?;
    let description = description.ok_or(format!("{FILE} has no `description`"))?;
    check_name(&name)?;
    let length = description.chars().count();
    // It goes into the model's instructions as one line: nothing that could pass for another.
    if length == 0 || length > MAX_DESCRIPTION || description.contains(is_break) {
        return Err(format!(
            "`description` must be one line of 1 to {MAX_DESCRIPTION} characters"
        ));
    }
    if let Some(author) = &author {
        check_author(author)?;
    }
    Ok(Skill {
        name,
        description,
        author,
    })
}

/// Strips at most one matching outer pair of double or single quotes from a front-matter value.
fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .or_else(|| {
            s.strip_prefix('\'')
                .and_then(|inner| inner.strip_suffix('\''))
        })
        .map_or(s, str::trim)
}

/// A control character, or a line or paragraph separator: nothing that could pass for another line.
fn is_break(c: char) -> bool {
    c.is_control() || c == '\u{2028}' || c == '\u{2029}'
}

/// The rule for the `author` of a skill, a workplace or a catalog entry, whichever way it comes
/// in: one line of 1 to `MAX_AUTHOR` characters. It is shown marked as not checked.
pub fn check_author(author: &str) -> Result<(), String> {
    if author.trim().is_empty() || author.chars().count() > MAX_AUTHOR || author.contains(is_break)
    {
        return Err(format!(
            "`author` must be one line of 1 to {MAX_AUTHOR} characters"
        ));
    }
    Ok(())
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ok = (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err("a skill's `name` must be 1 to 64 characters of a-z, 0-9 and -".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_matter_gives_name_and_description() {
        for line_break in ["\r", "\u{2028}", "\u{b}"] {
            let text = format!("---\nname: a\ndescription: b{line_break}- c (x): d\n---\n");
            assert!(parse(&text).is_err(), "{line_break:?}");
        }
        let text = "---\nname: pdf-forms\ndescription: \"Fill in PDF forms: use for any .pdf with fields.\"\nlicense: MIT\n---\n# How\nname: not-this\n";
        assert_eq!(
            parse(text),
            Ok(Skill {
                name: "pdf-forms".into(),
                description: "Fill in PDF forms: use for any .pdf with fields.".into(),
                author: None,
            })
        );
        assert_eq!(
            parse("---\r\nname: a\r\ndescription: b\r\n---\r\n")
                .unwrap()
                .name,
            "a"
        );
    }

    #[test]
    fn an_author_is_one_short_line_and_is_optional() {
        let with = |author: &str| format!("---\nname: a\ndescription: b\nauthor: {author}\n---\n");
        assert_eq!(
            parse(&with("Ada L.")).unwrap().author.as_deref(),
            Some("Ada L.")
        );
        assert_eq!(
            parse(&with("\"Ada, Bo\"")).unwrap().author.as_deref(),
            Some("Ada, Bo")
        );
        assert_eq!(
            parse("---\nname: a\ndescription: b\n---\n").unwrap().author,
            None
        );
        let long = "x".repeat(MAX_AUTHOR);
        assert!(parse(&with(&long)).is_ok());
        for bad in [
            String::new(),
            long + "x",
            "Ada\rBo".into(),
            "Ada\u{2028}Bo".into(),
        ] {
            assert!(
                parse(&with(&bad)).unwrap_err().contains("author"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_skill_file_without_what_is_needed_is_refused() {
        for (text, why) in [
            ("# Just text", "start with"),
            ("---\nname: a\ndescription: b\n", "closing"),
            ("---\ndescription: b\n---\n", "no `name`"),
            ("---\nname: a\n---\n", "no `description`"),
            ("---\nname: ../up\ndescription: b\n---\n", "a-z"),
            ("---\nname: Has Space\ndescription: b\n---\n", "a-z"),
            ("---\nname: a\ndescription:\n---\n", "1 to"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(why), "{text:?}: {error}");
        }
        let long = format!(
            "---\nname: a\ndescription: {}\n---\n",
            "x".repeat(MAX_DESCRIPTION + 1)
        );
        assert!(parse(&long).is_err());
    }

    #[test]
    fn unquoting_preserves_trailing_and_mismatched_quotes() {
        let skill =
            parse("---\nname: quote-test\ndescription: Use 'foo'\nauthor: O'Brien'\n---\nBody\n")
                .unwrap();
        assert_eq!(skill.description, "Use 'foo'");
        assert_eq!(skill.author.as_deref(), Some("O'Brien'"));

        let mismatched =
            parse("---\nname: quote-test\ndescription: \"foo'\nauthor: 'bar\"\n---\nBody\n")
                .unwrap();
        assert_eq!(mismatched.description, "\"foo'");
        assert_eq!(mismatched.author.as_deref(), Some("'bar\""));

        let matched = parse(
            "---\nname: 'quote-test'\ndescription: \"Use 'foo'\"\nauthor: ' O'Brien '\n---\nBody\n",
        )
        .unwrap();
        assert_eq!(matched.name, "quote-test");
        assert_eq!(matched.description, "Use 'foo'");
        assert_eq!(matched.author.as_deref(), Some("O'Brien"));
    }
}
