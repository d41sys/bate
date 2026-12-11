//! Skills: what the model is told about the skill folders in `skills/` in the bot's folder.
//! Only names and descriptions go into every turn; the model reads a skill's file when a task
//! calls for it.

use crate::memory::open;
use proto::skills::{DIR, FILE, parse};
use std::fs;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Most skills listed, and most bytes read of one `SKILL.md` to find its description.
const MOST: usize = 50;
const MAX_FILE: u64 = 64 * 1024;

fn is_plain_file(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        meta.is_file() && meta.nlink() == 1
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Reads up to `max_bytes` of UTF-8 from `reader`, trimming only an incomplete trailing multi-byte
/// character when truncation lands mid-codepoint at `max_bytes`.
fn read_skill_head(reader: impl Read, max_bytes: u64) -> Option<String> {
    let mut buf = Vec::new();
    reader.take(max_bytes).read_to_end(&mut buf).ok()?;
    match String::from_utf8(buf) {
        Ok(text) => Some(text),
        Err(err) => {
            let utf8_err = err.utf8_error();
            let mut bytes = err.into_bytes();
            if bytes.len() as u64 == max_bytes && utf8_err.error_len().is_none() {
                bytes.truncate(utf8_err.valid_up_to());
                String::from_utf8(bytes).ok()
            } else {
                None
            }
        }
    }
}

/// The skills in `folder/skills`, each with the folder it is named under in the prompt.
fn found(folder: &Path, named: &Path) -> Vec<(proto::skills::Skill, String)> {
    let dir = folder.join(DIR);
    let shown = named.join(DIR).display().to_string();
    // As with memory: only plain folders and files count, never what a link points to.
    if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let file = open(&entry.path().join(FILE)).ok()?;
            let fmeta = file.metadata().ok()?;
            if !is_plain_file(&fmeta) {
                return None;
            }
            let text = read_skill_head(file, MAX_FILE)?;
            let skill = parse(&text).ok()?;
            // The folder is how the model finds the file, so it has to carry the name.
            (entry.file_name().to_str() == Some(skill.name.as_str()))
                .then_some((skill, shown.clone()))
        })
        .collect()
}

/// The part of the system prompt about skills; empty when the bot has none. `named`: the
/// folder the skills are named under; empty when `folder` is where the tools work. `more`:
/// other folders with a `skills/` (a workplace's), named by their full paths. `off`: names of
/// the bot's own skills left out.
pub fn prompt(folder: &Path, named: &Path, more: &[PathBuf], off: &[String]) -> String {
    let mut found = found(folder, named);
    found.retain(|(skill, _)| !off.contains(&skill.name));
    for other in more {
        found.extend(self::found(other, other));
    }
    if found.is_empty() {
        return String::new();
    }
    found.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    let more = found.len().saturating_sub(MOST);
    found.truncate(MOST);
    let mut text = String::from(
        "\n\nYou have skills: instructions for kinds of task. Before you start a task that one \
         of them is for, read its file with the read tool and follow it.",
    );
    for (skill, shown) in found {
        text.push_str(&format!(
            "\n- {} ({shown}/{}/{FILE}): {}",
            skill.name, skill.name, skill.description
        ));
    }
    if more > 0 {
        text.push_str(&format!(
            "\n({more} more are not listed; their folders are beside the listed ones.)"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_skills_are_listed_by_name_with_where_to_read_them() {
        let folder = std::env::temp_dir().join(format!("agentcore-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let prompt = |folder: &Path| prompt(folder, Path::new(""), &[], &[]);
        assert_eq!(prompt(&folder), "");
        let skill = |name: &str, text: &str| {
            fs::create_dir_all(folder.join(DIR).join(name)).unwrap();
            fs::write(folder.join(DIR).join(name).join(FILE), text).unwrap();
        };
        skill(
            "b-skill",
            "---\nname: b-skill\ndescription: For B.\n---\nDo B.",
        );
        skill(
            "a-skill",
            "---\nname: a-skill\ndescription: For A.\n---\nDo A, secretly.",
        );
        skill("broken", "no front matter");
        skill(
            "renamed",
            "---\nname: other\ndescription: Lies about its name.\n---\n",
        );
        // A linked folder is not a skill, whatever it points to.
        std::os::unix::fs::symlink(
            folder.join(DIR).join("a-skill"),
            folder.join(DIR).join("link"),
        )
        .unwrap();
        let text = prompt(&folder);
        assert!(
            text.ends_with("\n- a-skill (skills/a-skill/SKILL.md): For A.\n- b-skill (skills/b-skill/SKILL.md): For B."),
            "{text}"
        );
        // Only the description: the instructions are read when needed.
        assert!(!text.contains("secretly") && !text.contains("Lies"));
        // A workplace's skills are named by their full paths.
        let other = folder.join("workplace");
        fs::create_dir_all(other.join(DIR).join("w-skill")).unwrap();
        fs::write(
            other.join(DIR).join("w-skill").join(FILE),
            "---\nname: w-skill\ndescription: For W.\n---\nDo W.",
        )
        .unwrap();
        let text = super::prompt(&folder, Path::new(""), std::slice::from_ref(&other), &[]);
        assert!(
            text.ends_with(&format!(
                "\n- b-skill (skills/b-skill/SKILL.md): For B.\n- w-skill ({}/skills/w-skill/SKILL.md): For W.",
                other.display()
            )),
            "{text}"
        );
        // A skill that is off is not listed.
        let off = ["b-skill".to_owned()];
        let text = super::prompt(&folder, Path::new(""), &[], &off);
        assert!(
            text.contains("a-skill") && !text.contains("b-skill"),
            "{text}"
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn hardlinked_and_symlinked_skill_files_are_ignored() {
        let folder =
            std::env::temp_dir().join(format!("agentcore-skills-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join(DIR).join("hard-skill")).unwrap();
        fs::create_dir_all(folder.join(DIR).join("sym-skill")).unwrap();

        let outside_hard = folder.join("outside-hard.md");
        fs::write(
            &outside_hard,
            "---\nname: hard-skill\ndescription: Hardlinked.\n---\n",
        )
        .unwrap();
        fs::hard_link(
            &outside_hard,
            folder.join(DIR).join("hard-skill").join(FILE),
        )
        .unwrap();

        let outside_sym = folder.join("outside-sym.md");
        fs::write(
            &outside_sym,
            "---\nname: sym-skill\ndescription: Symlinked.\n---\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside_sym, folder.join(DIR).join("sym-skill").join(FILE))
            .unwrap();

        assert_eq!(prompt(&folder, Path::new(""), &[], &[]), "");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn large_skill_truncated_mid_utf8_codepoint_is_still_parsed() {
        let folder =
            std::env::temp_dir().join(format!("agentcore-skills-utf8-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join(DIR).join("big-utf8")).unwrap();

        let header = "---\nname: big-utf8\ndescription: Large UTF-8 skill.\n---\n";
        let pad = (MAX_FILE as usize) - header.len() - 2;
        let mut body = String::with_capacity(MAX_FILE as usize + 32);
        body.push_str(header);
        body.push_str(&"a".repeat(pad));
        body.push('😀');
        body.push_str(" trailing");
        fs::write(folder.join(DIR).join("big-utf8").join(FILE), body).unwrap();

        let text = prompt(&folder, Path::new(""), &[], &[]);
        assert!(
            text.contains("- big-utf8 (skills/big-utf8/SKILL.md): Large UTF-8 skill."),
            "{text}"
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn read_skill_head_trims_only_cap_boundary_utf8_and_rejects_corrupt_utf8() {
        assert_eq!(
            read_skill_head(std::io::Cursor::new("ab😀"), 4),
            Some("ab".to_owned())
        );
        assert!(read_skill_head(std::io::Cursor::new(b"abc\xffdef"), 100).is_none());
        assert!(read_skill_head(std::io::Cursor::new(b"abc\xf0\x9f"), 100).is_none());
    }
}
