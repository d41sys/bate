//! The tokens in Rust are the tokens of the page: each constant has the value `tokens.css` gives
//! the property of its name, in the light block and in the dark one. A token changed in one and
//! not the other fails here.

#![cfg(feature = "gui")]

use common::{dark, light};
use native::tokens::{COLOR_TOKENS, SIZE_TOKENS, Tone};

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
