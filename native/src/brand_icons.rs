//! Bundled monochrome brand marks for connectors, channels, and installed agents
//! (matching `window/ui/src/brandIcons.ts` and `BrandIcon.tsx`, generated from
//! the same `simple-icons` pipeline). Zero runtime network calls.

use std::sync::LazyLock;
use weft::{Align, Color, El, Icon, Justify, icon, row, text};

use crate::brand_icons_data::{
    AGENT_ICON_SLUGS, BRAND_ICONS, BrandEntry, CHANNEL_ICON_SLUGS, CONNECTOR_ICON_SLUGS,
};
use crate::tokens::*;

/// Legal attribution shown once per catalog that renders third-party brand marks.
pub const TRADEMARK_NOTE: &str = "Product names and logos are trademarks of their respective owners, shown for identification only.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrandNamespace {
    Connector,
    Channel,
    Agent,
}

fn table(namespace: BrandNamespace) -> &'static [(&'static str, &'static str)] {
    match namespace {
        BrandNamespace::Connector => CONNECTOR_ICON_SLUGS,
        BrandNamespace::Channel => CHANNEL_ICON_SLUGS,
        BrandNamespace::Agent => AGENT_ICON_SLUGS,
    }
}

fn candidate_keys(id: &str) -> Vec<String> {
    let raw = id.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let lowered = raw.to_lowercase();
    let mut dashed = String::with_capacity(lowered.len());
    let mut prev_dash = false;
    for ch in lowered.chars() {
        if ch.is_whitespace() || matches!(ch, '_' | '.') {
            if !prev_dash {
                dashed.push('-');
                prev_dash = true;
            }
        } else {
            dashed.push(ch);
            prev_dash = false;
        }
    }
    let stripped = dashed
        .strip_prefix("mcp-")
        .unwrap_or(&dashed)
        .strip_suffix("-mcp")
        .or_else(|| {
            dashed
                .strip_prefix("mcp-")
                .unwrap_or(&dashed)
                .strip_suffix("-acp")
        })
        .unwrap_or(dashed.strip_prefix("mcp-").unwrap_or(&dashed))
        .to_owned();

    let mut out = Vec::with_capacity(4);
    for key in [raw.to_owned(), lowered, dashed, stripped] {
        if !key.is_empty() && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

fn index_of(namespace: BrandNamespace, id: &str) -> Option<usize> {
    let entries = table(namespace);
    for key in candidate_keys(id) {
        if let Some((_, slug)) = entries.iter().find(|(k, _)| *k == key) {
            return BRAND_ICONS.iter().position(|e| e.slug == *slug);
        }
    }
    None
}

/// Looks up the bundled brand entry for `(namespace, id)`, or `None` when unmapped.
pub fn brand_entry(namespace: BrandNamespace, id: &str) -> Option<&'static BrandEntry> {
    index_of(namespace, id).map(|at| &BRAND_ICONS[at])
}

/// Up to two uppercase initials for the monogram fallback (`"Google Maps"` -> `"GM"`).
pub fn brand_initials(name: &str) -> String {
    let cleaned = name.trim();
    if cleaned.is_empty() {
        return "?".to_owned();
    }
    let words: Vec<&str> = cleaned
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '.' | '/'))
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() >= 2 {
        let mut s = String::new();
        if let Some(a) = words[0].chars().next() {
            s.extend(a.to_uppercase());
        }
        if let Some(b) = words[1].chars().next() {
            s.extend(b.to_uppercase());
        }
        return s;
    }
    cleaned
        .chars()
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

fn svg(path: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"#000\">\
         <path d=\"{path}\"/></svg>"
    )
}

fn parsed() -> &'static [Icon] {
    static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
        BRAND_ICONS
            .iter()
            .map(|e| {
                Icon::from_svg(&format!("brand-{}", e.slug), &svg(e.path)).expect("valid brand SVG")
            })
            .collect()
    });
    &SET
}

/// Bare monochrome brand mark of `size` px tinted `color`, or `None` when unmapped.
pub fn brand_glyph<S>(
    namespace: BrandNamespace,
    id: &str,
    size: f32,
    color: Color,
) -> Option<El<S>> {
    let at = index_of(namespace, id)?;
    Some(
        icon(parsed()[at].clone())
            .size(size)
            .color(color)
            .el()
            .shrink(0.0),
    )
}

/// Square tile with the bundled monochrome brand mark, or a two-letter monogram when unmapped.
/// Uses `k.tile_fill()` so the mark steps cleanly off a connector or catalog tile (`--bg-soft`).
pub fn brand_mark<S>(k: &Tokens, namespace: BrandNamespace, id: &str, name: &str) -> El<S> {
    let box_el = row()
        .size(AVATAR_CHAT, AVATAR_CHAT)
        .shrink(0.0)
        .radius(RADIUS_M)
        .fill(k.tile_fill())
        .align(Align::Center)
        .justify(Justify::Center);
    if let Some(glyph) = brand_glyph(namespace, id, ICON - SPACE_0, k.fg_muted) {
        box_el.child(glyph)
    } else {
        box_el.child(
            text(brand_initials(name))
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .weight(WEIGHT_STRONG)
                .color(k.fg_muted),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_marks_parse_and_resolve() {
        assert_eq!(parsed().len(), BRAND_ICONS.len());
        for name in [
            "git",
            "linear",
            "notion",
            "sentry",
            "stripe",
            "fetch",
            "filesystem",
            "time",
            "sequential-thinking",
        ] {
            assert!(
                brand_entry(BrandNamespace::Connector, name).is_some(),
                "missing connector brand mark for {name}"
            );
        }
        assert_eq!(
            brand_entry(BrandNamespace::Connector, "mcp-linear").map(|e| e.title),
            Some("Linear")
        );
        assert_eq!(
            brand_entry(BrandNamespace::Channel, "telegram").map(|e| e.title),
            Some("Telegram")
        );
        assert_eq!(
            brand_entry(BrandNamespace::Channel, "discord").map(|e| e.title),
            Some("Discord")
        );
        assert_eq!(
            brand_entry(BrandNamespace::Agent, "Claude Code").map(|e| e.title),
            Some("Claude")
        );
        assert_eq!(
            brand_entry(BrandNamespace::Agent, "codex-acp").map(|e| e.title),
            Some("Codex")
        );
        assert_eq!(
            brand_entry(BrandNamespace::Agent, "opencode").map(|e| e.title),
            Some("opencode")
        );
        assert_eq!(
            brand_entry(BrandNamespace::Agent, "Gemini CLI").map(|e| e.title),
            Some("Google Gemini")
        );
        assert!(brand_entry(BrandNamespace::Connector, "my-custom-server").is_none());
    }

    #[test]
    fn initials_fallback_handles_words_and_empty() {
        assert_eq!(brand_initials("Google Maps"), "GM");
        assert_eq!(brand_initials("my-custom-server"), "MC");
        assert_eq!(brand_initials("fetch"), "FE");
        assert_eq!(brand_initials(""), "?");
    }
}
