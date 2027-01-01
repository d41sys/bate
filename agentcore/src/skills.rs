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
}
