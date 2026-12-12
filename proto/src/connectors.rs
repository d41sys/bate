//! Connectors: MCP servers stored per bot. Shapes of `list_connectors` and
//! `set_connector`; the rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Per-connector filter over a server's tool names (matched against the server's raw tool name).
/// Patterns support exact match and `*` wildcard globs (`read_*`, `*_delete`, `*admin*`).
/// `deny` takes precedence over `allow`; an empty `allow` list allows everything not denied.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolFilter {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
}

impl ToolFilter {
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.deny.is_empty()
    }

    pub fn allows(&self, name: &str) -> bool {
        if self.deny.iter().any(|p| glob_match(p, name)) {
            return false;
        }
        self.allow.is_empty() || self.allow.iter().any(|p| glob_match(p, name))
    }
}

/// Matches `text` against `pattern` where `*` matches any sequence of zero or more characters.
fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((star_pi, star_ti)) = star {
            let next_ti = star_ti + 1;
            star = Some((star_pi, next_ti));
            pi = star_pi + 1;
            ti = next_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// How the engine reaches the server. Values in `env` and `headers` are plain text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Transport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connector {
    /// 1 to 40 characters of `[a-z0-9_-]`, unique per bot.
    pub name: String,
    pub enabled: bool,
    pub transport: Transport,
    /// The server signs its users in with OAuth. HTTP only. The service keeps the tokens and
    /// gives the engine a local address in place of `url`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oauth: bool,
    /// With `oauth`: this app's id at a server that does not register apps by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Output only, with `oauth`: whether the user is signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
    /// Optional allow/deny filter over the server's tool names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_filter: Option<ToolFilter>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_filter_empty_allows_all() {
        let empty = ToolFilter::default();
        assert!(empty.is_empty());
        assert!(empty.allows("anything"));
        assert!(empty.allows("read_file"));
    }

    #[test]
    fn tool_filter_allow_deny_globs_and_precedence() {
        let filter = ToolFilter {
            allow: vec!["read_*".into(), "list".into(), "*status*".into()],
            deny: vec!["*_delete".into(), "*admin*".into(), "read_secret".into()],
        };
        assert!(!filter.is_empty());
        assert!(filter.allows("read_file"));
        assert!(filter.allows("read_"));
        assert!(filter.allows("list"));
        assert!(filter.allows("get_status_v2"));
        assert!(!filter.allows("write_file"));
        assert!(!filter.allows("list_all"));
        // Deny takes precedence over allow.
        assert!(!filter.allows("read_secret"));
        assert!(!filter.allows("read_admin_panel"));
        assert!(!filter.allows("read_user_delete"));
        assert!(!filter.allows("status_delete"));
    }

    #[test]
    fn tool_filter_deny_only_allows_everything_else() {
        let filter = ToolFilter {
            allow: Vec::new(),
            deny: vec!["*_delete".into(), "drop**table".into()],
        };
        assert!(!filter.is_empty());
        assert!(filter.allows("create_user"));
        assert!(!filter.allows("user_delete"));
        assert!(!filter.allows("a_b_delete"));
        assert!(!filter.allows("drop_big_table"));
        assert!(!filter.allows("droptable"));
    }

    #[test]
    fn connector_json_round_trip_and_none_omission() {
        let base = Connector {
            name: "demo".into(),
            enabled: true,
            transport: Transport::Http {
                url: "https://mcp.example.com".into(),
                headers: BTreeMap::new(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };
        let raw = serde_json::to_string(&base).unwrap();
        assert!(!raw.contains("toolFilter"), "{raw}");
        let parsed: Connector = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed, base);

        let filtered = Connector {
            tool_filter: Some(ToolFilter {
                allow: vec!["read_*".into()],
                deny: Vec::new(),
            }),
            ..base
        };
        let raw_filtered = serde_json::to_string(&filtered).unwrap();
        assert!(raw_filtered.contains("\"toolFilter\""), "{raw_filtered}");
        assert!(
            raw_filtered.contains("\"allow\":[\"read_*\"]"),
            "{raw_filtered}"
        );
        assert!(!raw_filtered.contains("\"deny\""), "{raw_filtered}");
        let parsed_filtered: Connector = serde_json::from_str(&raw_filtered).unwrap();
        assert_eq!(parsed_filtered, filtered);
    }
}
