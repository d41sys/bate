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
/// Default token cap for the skills section of the system prompt.
pub const DEFAULT_TOKEN_BUDGET: usize = 4_096;
const HEADER: &str = "\n\nYou have skills: instructions for kinds of task. Before you start a task that one \
     of them is for, read its file with the read tool and follow it.";

fn estimate_tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

fn trigger_score(skill: &proto::skills::Skill, prompt_lower: &str) -> usize {
    if prompt_lower.is_empty() {
        return 0;
    }
    skill
        .triggers
        .iter()
        .filter(|t| {
            let needle = t.trim().to_lowercase();
            !needle.is_empty() && prompt_lower.contains(&needle)
        })
        .count()
}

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
    prompt_budgeted(folder, named, more, off, None, None)
}

/// Like `prompt`, with optional case-insensitive trigger scoring against `user_prompt` and an
/// optional deterministic token cap (`bytes.div_ceil(4)`). Skills are ordered by
/// `(score DESC, name ASC)` — preserving alphabetical order when all scores are 0 — and capped
/// by both `MOST` (50) and `token_budget`.
pub fn prompt_budgeted(
    folder: &Path,
    named: &Path,
    more: &[PathBuf],
    off: &[String],
    user_prompt: Option<&str>,
    token_budget: Option<usize>,
) -> String {
    let mut found = found(folder, named);
    found.retain(|(skill, _)| !off.contains(&skill.name));
    for other in more {
        found.extend(self::found(other, other));
    }
    if found.is_empty() {
        return String::new();
    }
    let prompt_lower = user_prompt
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_lowercase)
        .unwrap_or_default();
    let mut scored: Vec<(usize, proto::skills::Skill, String)> = found
        .into_iter()
        .map(|(skill, shown)| (trigger_score(&skill, &prompt_lower), skill, shown))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));

    let total = scored.len();
    let mut used_tokens = estimate_tokens(HEADER.len());
    let mut selected = Vec::new();
    for (_, skill, shown) in scored {
        if selected.len() >= MOST {
            break;
        }
        let line = format!(
            "\n- {} ({shown}/{}/{FILE}): {}",
            skill.name, skill.name, skill.description
        );
        if let Some(budget) = token_budget {
            let cost = estimate_tokens(line.len());
            if used_tokens.saturating_add(cost) > budget {
                continue;
            }
            used_tokens += cost;
        }
        selected.push(line);
    }
    if selected.is_empty() {
        return String::new();
    }
    let omitted = total.saturating_sub(selected.len());
    let mut text = String::from(HEADER);
    for line in selected {
        text.push_str(&line);
    }
    if omitted > 0 {
        text.push_str(&format!(
            "\n({omitted} more are not listed; their folders are beside the listed ones.)"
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

    #[test]
    fn prompt_budgeted_prioritizes_trigger_matches_breaks_ties_and_emits_footer() {
        let folder =
            std::env::temp_dir().join(format!("agentcore-skills-budget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let write_skill = |name: &str, desc: &str, triggers: &[&str]| {
            fs::create_dir_all(folder.join(DIR).join(name)).unwrap();
            let trig = if triggers.is_empty() {
                String::new()
            } else {
                format!("triggers: [{}]\n", triggers.join(", "))
            };
            fs::write(
                folder.join(DIR).join(name).join(FILE),
                format!("---\nname: {name}\ndescription: {desc}\n{trig}---\nBody.\n"),
            )
            .unwrap();
        };

        let pad = "d".repeat(160);
        write_skill("alpha", &format!("Alpha {pad}"), &[]);
        write_skill("beta", &format!("Beta {pad}"), &["deploy"]);
        write_skill("zeta", &format!("Zeta {pad}"), &["DEPLOY", "rollback"]);
        write_skill("gamma", &format!("Gamma {pad}"), &["deploy"]);

        // With no matching triggers, alphabetical order is preserved.
        let unscored = prompt_budgeted(&folder, Path::new(""), &[], &[], Some("hello"), None);
        let alpha_pos = unscored.find("- alpha ").unwrap();
        let beta_pos = unscored.find("- beta ").unwrap();
        let gamma_pos = unscored.find("- gamma ").unwrap();
        let zeta_pos = unscored.find("- zeta ").unwrap();
        assert!(alpha_pos < beta_pos && beta_pos < gamma_pos && gamma_pos < zeta_pos);

        // Case-insensitive trigger scoring puts zeta (score 2) first, then beta & gamma (score 1,
        // tied -> alphabetical beta before gamma), then alpha (score 0).
        let full_scored = prompt_budgeted(
            &folder,
            Path::new(""),
            &[],
            &[],
            Some("Please DEPLOY with a rollback plan"),
            None,
        );
        let z = full_scored.find("- zeta ").unwrap();
        let b = full_scored.find("- beta ").unwrap();
        let g = full_scored.find("- gamma ").unwrap();
        let a = full_scored.find("- alpha ").unwrap();
        assert!(z < b && b < g && g < a, "{full_scored}");

        // Under a tight token cap (~header 38 tokens + 2 lines of ~52 tokens each = ~142 tokens),
        // only the top 2 skills (zeta and beta) fit and the footer reports 2 omitted.
        let header_tokens = estimate_tokens(HEADER.len());
        let line_sample = format!("\n- zeta (skills/zeta/{FILE}): Zeta {pad}");
        let budget = header_tokens + 2 * estimate_tokens(line_sample.len()) + 4;
        let tight = prompt_budgeted(
            &folder,
            Path::new(""),
            &[],
            &[],
            Some("Please DEPLOY with a rollback plan"),
            Some(budget),
        );
        assert!(tight.contains("- zeta "), "{tight}");
        assert!(tight.contains("- beta "), "{tight}");
        assert!(!tight.contains("- gamma "), "{tight}");
        assert!(!tight.contains("- alpha "), "{tight}");
        assert!(
            tight.ends_with("\n(2 more are not listed; their folders are beside the listed ones.)"),
            "{tight}"
        );

        fs::remove_dir_all(&folder).unwrap();
    }
}
