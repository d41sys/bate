//! Layer-2 Workflows: Plain-text `SKILL.md` / YAML Recipes declaring a prompt, optional
//! schedule or zero-token Watch, and required Layer-1 plugin IDs. One-click install resolves
//! dependencies and creates the Routine/Watch on the target bot.

use proto::routines::{Frequency, Routine, Schedule, Watch};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub description: String,
    pub prompt: String,
    #[serde(default)]
    pub plugins: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<Watch>,
}

/// Parses a plain-text YAML-frontmatter Markdown recipe (`--- ... ---\n<body>`).
pub fn parse(text: &str) -> Result<Recipe, String> {
    let text = text.trim_start_matches('\u{feff}');
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        .ok_or("recipe must begin with YAML frontmatter `---`")?;
    let (front, body) = rest
        .split_once("\n---\n")
        .or_else(|| rest.split_once("\r\n---\r\n"))
        .ok_or("recipe frontmatter is missing closing `---`")?;
    let prompt = body.trim().to_owned();
    if prompt.is_empty() {
        return Err("recipe prompt body must not be empty".into());
    }

    let mut id = String::new();
    let mut name = String::new();
    let mut description = String::new();
    let mut plugins = Vec::new();
    let mut sched_freq: Option<Frequency> = None;
    let mut sched_time: Option<String> = None;
    let mut sched_interval: u32 = 1;
    let mut watch_connector: Option<String> = None;
    let mut watch_tool: Option<String> = None;
    let mut watch_every: u32 = 15;
    let mut watch_args: Map<String, Value> = Map::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Top,
        Plugins,
        Schedule,
        Watch,
        WatchArgs,
    }
    let mut sec = Section::Top;
    for raw in front.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        if indent == 0 {
            sec = Section::Top;
        } else if indent == 2 && sec == Section::WatchArgs {
            sec = Section::Watch;
        }
        if sec == Section::Plugins
            && let Some(item) = trimmed.strip_prefix("- ")
        {
            let val = unquote(item.trim());
            if !val.is_empty() {
                plugins.push(val);
            }
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = unquote(v.trim());
        match (sec, key) {
            (Section::Top, "id") => id = val,
            (Section::Top, "name") => name = val,
            (Section::Top, "description") => description = val,
            (Section::Top, "plugins") => {
                if val.is_empty() {
                    sec = Section::Plugins;
                } else {
                    for p in val.trim_matches(['[', ']']).split(',') {
                        let p = unquote(p.trim());
                        if !p.is_empty() {
                            plugins.push(p);
                        }
                    }
                }
            }
            (Section::Top, "schedule") => sec = Section::Schedule,
            (Section::Top, "watch") => sec = Section::Watch,
            (Section::Schedule, "frequency") => {
                sched_freq = Some(parse_freq(&val)?);
            }
            (Section::Schedule, "time") => sched_time = Some(val),
            (Section::Schedule, "interval") => {
                sched_interval = val.parse().map_err(|_| "invalid schedule.interval")?;
            }
            (Section::Watch, "connector") => watch_connector = Some(val),
            (Section::Watch, "tool") => watch_tool = Some(val),
            (Section::Watch, "every") => {
                watch_every = val.parse().map_err(|_| "invalid watch.every")?;
            }
            (Section::Watch, "arguments") => sec = Section::WatchArgs,
            (Section::WatchArgs, arg_key) => {
                watch_args.insert(arg_key.to_owned(), Value::String(val));
            }
            _ => {}
        }
    }
    if id.is_empty() || name.is_empty() {
        return Err("recipe frontmatter requires `id` and `name`".into());
    }
    let schedule = match (sched_freq, sched_time) {
        (Some(frequency), Some(time)) => Some(Schedule {
            frequency,
            interval: sched_interval.max(1),
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time,
            timezone: None,
            run_at_ms: None,
        }),
        _ => None,
    };
    let watch = match (watch_connector, watch_tool) {
        (Some(connector), Some(tool)) => Some(Watch {
            connector,
            tool,
            arguments: watch_args,
            every: watch_every.clamp(5, 1440),
        }),
        _ => None,
    };
    Ok(Recipe {
        id,
        name,
        description,
        prompt,
        plugins,
        schedule,
        watch,
    })
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1].to_owned()
    } else {
        s.to_owned()
    }
}

fn parse_freq(s: &str) -> Result<Frequency, String> {
    match s.to_ascii_lowercase().as_str() {
        "minutes" => Ok(Frequency::Minutes),
        "hourly" => Ok(Frequency::Hourly),
        "daily" => Ok(Frequency::Daily),
        "weekly" => Ok(Frequency::Weekly),
        "monthly" => Ok(Frequency::Monthly),
        "yearly" => Ok(Frequency::Yearly),
        _ => Err(format!("unknown schedule frequency `{s}`")),
    }
}

/// Converts a parsed `Recipe` into an enabled `Routine` ready to save onto a bot.
pub fn to_routine(recipe: &Recipe) -> Routine {
    Routine {
        id: None,
        name: recipe.name.clone(),
        prompt: recipe.prompt.clone(),
        enabled: true,
        schedule: recipe.schedule.clone(),
        watch: recipe.watch.clone(),
        ..Routine::default()
    }
}

/// Loads all `.md` recipe files from `dir`.
pub fn load_dir(dir: &Path) -> Vec<Recipe> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("md")
            && let Ok(text) = fs::read_to_string(&p)
            && let Ok(r) = parse(&text)
        {
            out.push(r);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Discovers starter recipes shipped in the repo/bundle alongside user recipes in `APPD_HOME/recipes`.
pub fn list_all() -> Vec<Recipe> {
    let mut dirs = vec![crate::paths::home().join("recipes")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.join("recipes"));
    }
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../recipes"));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for d in dirs {
        for r in load_dir(&d) {
            if seen.insert(r.id.clone()) {
                out.push(r);
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_yaml_recipe_with_schedule_watch_and_plugin_dependencies() {
        let md = r#"---
id: page-watch
name: Page Watch
description: Zero-token SHA-256 page change monitor.
plugins:
  - browser
watch:
  connector: browser
  tool: page_watch_hash
  every: 15
  arguments:
    url: "https://status.example.com"
    selector: ".status"
---
Compare the updated page content against the previous snapshot. If nothing material changed, call `nothing_to_report`. Otherwise emit an Actionable Brief Card.
"#;
        let recipe = parse(md).unwrap();
        assert_eq!(recipe.id, "page-watch");
        assert_eq!(recipe.plugins, vec!["browser"]);
        let watch = recipe.watch.as_ref().unwrap();
        assert_eq!(watch.connector, "browser");
        assert_eq!(watch.tool, "page_watch_hash");
        assert_eq!(watch.every, 15);
        assert_eq!(watch.arguments["url"], "https://status.example.com");
        assert!(recipe.prompt.contains("nothing_to_report"));

        let routine = to_routine(&recipe);
        assert!(routine.enabled);
        assert_eq!(routine.name, "Page Watch");
        assert!(routine.watch.is_some());
    }
}
