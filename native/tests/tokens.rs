//! The tokens in Rust are the tokens of the page: each constant has the value `tokens.css` gives
//! the property of its name, in the light block and in the dark one. A token changed in one and
//! not the other fails here.

#![cfg(feature = "gui")]

use common::{STYLE, dark, light, px, rule, words};
use native::tokens::{self, COLOR_TOKENS, SIZE_TOKENS, Tone};
use weft::{Edges, Scheme};
use weft_md::{CodeHeader, Quote, TableRules};

mod common;

/// `oklch(99.4% 0.001 285)` or `oklch(15% 0 0 / .35)`.
fn tone(value: &str) -> Tone {
    let inner = value
        .strip_prefix("oklch(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or_else(|| panic!("`{value}` is not an oklch colour"));
    let (colour, alpha) = match inner.split_once('/') {
        Some((c, a)) => (c, a.trim().parse::<f32>().expect("an alpha")),
        None => (inner, 1.0),
    };
    let mut parts = colour.split_whitespace();
    let l = parts
        .next()
        .expect("l")
        .trim_end_matches('%')
        .parse::<f32>()
        .expect("l");
    let c = parts.next().expect("c").parse::<f32>().expect("c");
    let h = parts.next().expect("h").parse::<f32>().expect("h");
    Tone::new(l, c, h).alpha(alpha)
}

fn same(a: Tone, b: Tone, what: &str) {
    let close = |x: f32, y: f32| (x - y).abs() < 1e-4;
    assert!(
        close(a.l, b.l) && close(a.c, b.c) && close(a.h, b.h) && close(a.a, b.a),
        "{what}: Rust has {a:?}, the stylesheet {b:?}"
    );
}

#[test]
fn each_colour_has_the_value_of_the_stylesheet_in_light_and_in_dark() {
    let (light, dark) = (light(), dark());
    for (name, pair) in COLOR_TOKENS {
        let in_light = light
            .get(*name)
            .unwrap_or_else(|| panic!("--{name} is not in the stylesheet"));
        // `--on-bubble-user` and `--fill` are `var(...)`: not colours of their own, and not listed.
        same(pair.light, tone(in_light), &format!("--{name} (light)"));
        let in_dark = dark.get(*name).unwrap_or(in_light);
        same(pair.dark, tone(in_dark), &format!("--{name} (dark)"));
    }
}

#[test]
fn every_colour_of_the_stylesheet_is_a_constant() {
    let listed: Vec<&str> = COLOR_TOKENS.iter().map(|(n, _)| *n).collect();
    for (name, value) in light() {
        if value.starts_with("oklch(") {
            assert!(listed.contains(&name.as_str()), "--{name} has no constant");
        }
    }
}

#[test]
fn each_size_has_the_value_of_the_stylesheet() {
    let light = light();
    for (name, value) in SIZE_TOKENS {
        let css = light
            .get(*name)
            .unwrap_or_else(|| panic!("--{name} is not in the stylesheet"));
        let px: f32 = css
            .strip_suffix("px")
            .unwrap_or_else(|| panic!("--{name} is `{css}`, not px"))
            .parse()
            .expect("a number");
        assert_eq!(*value, px, "--{name}");
    }
}

#[test]
fn the_tracking_of_headings_is_the_stylesheets_in_em() {
    let css = light();
    let em: f32 = css["tracking-head"]
        .strip_suffix("em")
        .expect("--tracking-head is in em")
        .parse()
        .expect("a number");
    assert_eq!(native::tokens::TRACKING_HEAD, em);
}

#[test]
fn the_theme_is_made_of_the_tokens() {
    use native::tokens::{self, Tokens};
    use weft::Scheme;
    for scheme in [Scheme::Light, Scheme::Dark] {
        let theme = tokens::theme(scheme);
        let k = Tokens::of(scheme);
        assert_eq!(theme.scheme, scheme);
        assert_eq!(theme.colors.page, k.bg);
        assert_eq!(theme.colors.line, k.border);
        assert_eq!(theme.colors.accent, k.accent);
        assert_eq!(theme.text.md.size, 16.0);
        assert_eq!(theme.text.md.line, 28.0);
    }
    assert_ne!(
        tokens::theme(Scheme::Light).colors.page,
        tokens::theme(Scheme::Dark).colors.page
    );
}

/// `0 0 0 1px oklch(15% 0 0 / .07), 0 1px 2px oklch(...)`: the layers of a shadow, as the
/// stylesheet writes them (`x y blur spread colour`).
fn layers(value: &str) -> Vec<(f32, f32, f32, f32, Tone)> {
    let (mut out, mut depth, mut layer) = (Vec::new(), 0, String::new());
    for c in value.chars().chain([',']) {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            let at = layer.find("oklch(").expect("a colour");
            let n: Vec<f32> = layer[..at]
                .split_whitespace()
                .map(|w| w.trim_end_matches("px").parse().expect("a length"))
                .collect();
            out.push((
                n[0],
                n[1],
                n[2],
                n.get(3).copied().unwrap_or(0.0),
                tone(layer[at..].trim()),
            ));
            layer.clear();
        } else {
            layer.push(c);
        }
    }
    out
}

#[test]
fn each_shadow_is_the_stack_the_stylesheet_gives_it_in_light_and_in_dark() {
    let (light, dark) = (light(), dark());
    type Stack = dyn Fn(Scheme) -> Vec<weft::Shadow>;
    let stacks: [(&str, Box<Stack>); 5] = [
        ("shadow-0", Box::new(tokens::shadow_0)),
        ("shadow-1", Box::new(tokens::shadow_1)),
        ("shadow-2", Box::new(tokens::shadow_2)),
        ("shadow-box", Box::new(|s| tokens::shadow_box(s, false))),
        (
            "shadow-box-focus",
            Box::new(|s| tokens::shadow_box(s, true)),
        ),
    ];
    for (name, stack) in &stacks {
        for (scheme, block) in [(Scheme::Light, &light), (Scheme::Dark, &dark)] {
            let css = block.get(*name).unwrap_or(&light[*name]);
            let want = layers(css);
            let have = stack(scheme);
            assert_eq!(have.len(), want.len(), "--{name} ({scheme:?}): {css}");
            for (h, (x, y, blur, spread, tone)) in have.iter().zip(want) {
                let what = format!("--{name} ({scheme:?})");
                assert_eq!(
                    (h.offset.x, h.offset.y, h.blur, h.spread),
                    (x, y, blur, spread),
                    "{what}"
                );
                let c = tone.color();
                let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
                assert!(
                    close(h.color.r, c.r)
                        && close(h.color.g, c.g)
                        && close(h.color.b, c.b)
                        && close(h.color.a, c.a),
                    "{what}: {:?} against {c:?}",
                    h.color
                );
            }
        }
    }
}

/// What the page's rules for a reply's Markdown (`.bubble ...`) say, against what the theme and
/// the style give the engine that draws it.
#[test]
fn a_replys_markdown_is_set_as_the_pages_rules_set_it() {
    let t = tokens::theme(Scheme::Light);
    let p = &t.prose;
    let size = |selector: &str| {
        (
            px(&rule(selector, "font-size")),
            px(&rule(selector, "line-height")),
        )
    };
    // Two sizes of heading, and the text's own for the rest, all strong.
    let (h12, line12) = size(".bubble :is(h1, h2)");
    assert_eq!(
        (p.h1.size, p.h1.line, p.h2.size, p.h2.line),
        (h12, line12, h12, line12)
    );
    let (text, line) = size(".bubble");
    for h in [p.h3, p.h4, p.h5, p.h6] {
        assert_eq!((h.size, h.line), (text, line));
    }
    assert_eq!(
        f32::from(p.heading_weight),
        px(&rule(".bubble :is(h1, h2, h3, h4, h5, h6)", "font-weight"))
    );
    // Tracking: h1 and h2 are set `--tracking-head` (em) apart, as the page's own titles are; the
    // others have none.
    assert_eq!(
        rule(".bubble :is(h1, h2)", "letter-spacing"),
        "var(--tracking-head)"
    );
    assert_eq!(
        rule(".bubble :is(h1, h2, h3, h4, h5, h6)", "letter-spacing"),
        "0"
    );
    assert_eq!(
        p.heading_tracking,
        [
            h12 * tokens::TRACKING_HEAD,
            h12 * tokens::TRACKING_HEAD,
            0.0,
            0.0,
            0.0,
            0.0
        ]
    );
    // A heading's margin and a rule's collapse into the step between two blocks on the page, and
    // add to it in the engine: what the theme holds is what the page's goes beyond that step.
    let step = px(&words(&rule("p", "margin"))[0]);
    assert_eq!(p.gap, step, "the step between two blocks");
    let beyond = |margin: f32| (margin - step).max(0.0);
    let heading = words(&rule(".bubble :is(h1, h2, h3, h4, h5, h6)", "margin"));
    for (level, m) in p.heading_margin.iter().enumerate() {
        assert_eq!(m.above, beyond(px(&heading[0])), "above an h{}", level + 1);
        assert_eq!(m.below, beyond(px(&heading[2])), "below an h{}", level + 1);
    }
    let hr = words(&rule(".bubble hr", "margin"));
    assert_eq!(p.rule_margin.above, beyond(px(&hr[0])), "above a rule");
    assert_eq!(p.rule_margin.below, beyond(px(&hr[0])), "below a rule");
    // A list's marks are in its padding; its items are close; blocks are a step apart.
    assert_eq!(p.marker_w, px(&rule(".bubble :is(ul, ol)", "padding-left")));
    assert_eq!(p.gap_tight, px(&words(&rule(".bubble li", "margin"))[0]));
    assert_eq!(p.gap, px(&words(&rule(".bubble :is(ul, ol)", "margin"))[0]));
    // A quote is a soft block with the radius of a control; its sides are as far in as the page's.
    let quote = words(&rule(".bubble blockquote", "padding"));
    assert_eq!(
        p.quote_pad_y,
        px(&quote[0]),
        "above and below a quote's text"
    );
    assert_eq!(
        p.quote_pad_x,
        px(&quote[1]),
        "at the sides of a quote's text"
    );
    assert_eq!(
        rule(".bubble blockquote", "color"),
        "var(--fg-muted)",
        "a quote is in the muted colour"
    );
    assert_eq!(p.quote_text, Some(t.colors.text_muted));
    assert_eq!(
        t.radii.medium,
        px(&rule(".bubble blockquote", "border-radius"))
    );
    assert_eq!(rule(".bubble blockquote", "background"), "var(--bg-soft)");
    assert_eq!(native::view::MARKDOWN.quote, Quote::Soft);
    // A table: a cell's text is the reply's, and its room is the page's, side by side.
    let cell = words(&rule(".bubble th, .bubble td", "padding"));
    assert_eq!(cell.len(), 4);
    assert_eq!(
        p.cell_pad,
        Edges {
            top: px(&cell[0]),
            right: px(&cell[1]),
            bottom: px(&cell[2]),
            left: px(&cell[3]),
        },
        "the room of a cell"
    );
    let cell_text = p.cell_text.expect("a cell has a size of its own");
    assert_eq!(
        (cell_text.size, cell_text.line),
        (text, line),
        "the text of a cell is the reply's"
    );
    assert_eq!(
        rule(".bubble th", "border-bottom"),
        "1px solid var(--border-strong)"
    );
    assert_eq!(native::view::MARKDOWN.table_rules, TableRules::HeadLine);
    // Code: `.92em` of the text on the text's line, on the fill, with no line round it, its tools
    // over the corner while it is pointed at.
    assert_eq!(
        rule("code, pre, kbd", "font-size"),
        "max(.92em, var(--size-small))"
    );
    assert_eq!(tokens::SIZE_CODE, 0.92 * text);
    assert!(tokens::SIZE_CODE >= px("var(--size-small)"));
    assert_eq!(t.text.sm.size, tokens::SIZE_CODE);
    assert_eq!(
        t.text.sm.line + 2.0,
        line,
        "a block of code is on the text's line"
    );
    let pre = words(&rule("pre", "padding"));
    assert_eq!(p.code_pad_y, px(&pre[0]), "the top and foot of a block");
    assert_eq!(p.code_pad_x, px(&pre[1]), "the sides of a block");
    assert_eq!(rule("pre", "background"), "var(--fill)");
    assert_eq!(t.code.surface, tokens::Tokens::of(Scheme::Light).fill());
    assert!(!rule("pre", "border-radius").is_empty() && !STYLE.contains("pre { border"));
    assert!(STYLE.contains(".code:hover .tools"));
    assert_eq!(native::view::MARKDOWN.code_header, CodeHeader::Hover);
    const { assert!(!native::view::MARKDOWN.code_border) };
}

/// The sizes of the prose are the page's in the dark appearance as in the light; the quote's
/// text is the muted colour of each.
#[test]
fn the_prose_is_the_same_size_in_light_and_in_dark_and_a_quote_is_muted_in_both() {
    let (light, dark) = (
        tokens::theme(Scheme::Light).prose,
        tokens::theme(Scheme::Dark).prose,
    );
    assert_eq!(
        weft::Prose {
            quote_text: None,
            ..light.clone()
        },
        weft::Prose {
            quote_text: None,
            ..dark.clone()
        }
    );
    for scheme in [Scheme::Light, Scheme::Dark] {
        let t = tokens::theme(scheme);
        assert_eq!(t.prose.quote_text, Some(t.colors.text_muted));
    }
    assert_ne!(light.quote_text, dark.quote_text);
}

/// Menus, selects and tooltips are the page's sizes: its own `--size-ui` in a menu and a select,
/// `--size-small` in a tip.
#[test]
fn the_text_of_a_menu_a_select_and_a_tip_is_13_13_and_12() {
    let t = tokens::theme(Scheme::Light);
    // (`each_size_has_the_value_of_the_stylesheet` holds these two to the stylesheet.)
    assert_eq!(t.text.menu, tokens::SIZE_UI);
    assert_eq!(t.text.select, tokens::SIZE_UI);
    assert_eq!(t.text.tooltip, tokens::SIZE_SMALL);
    assert_eq!(
        (t.text.menu, t.text.select, t.text.tooltip),
        (13.0, 13.0, 12.0)
    );
}
