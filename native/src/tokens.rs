//! The design tokens of `docs/design-system.md`, as Rust constants under the names of
//! `window/ui/src/tokens.css`: `--bg-side` is `BG_SIDE`, `--space-3` is `SPACE_3`.
//!
//! A colour is a [`Pair`] of the light and the dark value, each an OKLCH [`Tone`] written as the
//! stylesheet writes it, so the two cannot drift apart. [`theme`] turns them into the weft
//! `Theme` the whole window reads; `Tokens` holds the colours of one scheme for what the theme
//! has no name for.

use weft::{Color, ColorExt, Edges, Margin, Scheme, Shadow, SpringSpec, TextSize, Theme};

/// A colour in OKLCH: lightness 0 to 1, chroma, hue in degrees, opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tone {
    /// Lightness, 0 to 1.
    pub l: f32,
    pub c: f32,
    /// Hue in degrees.
    pub h: f32,
    pub a: f32,
}

impl Tone {
    /// `l` is a percentage, as `oklch(99.4% 0.001 285)` writes it.
    pub const fn new(l: f32, c: f32, h: f32) -> Tone {
        Tone {
            l: l / 100.0,
            c,
            h,
            a: 1.0,
        }
    }

    pub const fn alpha(self, a: f32) -> Tone {
        Tone { a, ..self }
    }

    /// The colour in sRGB; one outside the gamut is cut to its edge.
    pub fn color(self) -> Color {
        let (sin, cos) = self.h.to_radians().sin_cos();
        let (a, b) = (self.c * cos, self.c * sin);
        let l = (self.l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (self.l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (self.l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let encode = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            if v <= 0.003_130_8 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            }
        };
        Color::new(
            encode(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s),
            encode(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s),
            encode(-0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s),
            self.a,
        )
    }
}

/// A token that has a light and a dark value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    pub light: Tone,
    pub dark: Tone,
}

impl Pair {
    pub const fn new(light: Tone, dark: Tone) -> Pair {
        Pair { light, dark }
    }

    /// The same in both: a token the dark block of the stylesheet does not change.
    pub const fn same(tone: Tone) -> Pair {
        Pair {
            light: tone,
            dark: tone,
        }
    }

    pub fn of(self, scheme: Scheme) -> Color {
        match scheme {
            Scheme::Light => self.light.color(),
            Scheme::Dark => self.dark.color(),
        }
    }
}

const fn t(l: f32, c: f32, h: f32) -> Tone {
    Tone::new(l, c, h)
}

pub const BG: Pair = Pair::new(t(100.0, 0.0, 0.0), t(21.5, 0.016, 245.0));
pub const BG_SIDE: Pair = Pair::new(t(95.4, 0.006, 245.0), t(17.5, 0.015, 245.0));
pub const BG_RAISED: Pair = Pair::new(t(100.0, 0.0, 0.0), t(26.5, 0.018, 245.0));
/// A card on a sheet: a tone, with no line round it.
pub const BG_CARD: Pair = Pair::new(t(97.6, 0.004, 245.0), t(25.0, 0.017, 245.0));
pub const BG_SOFT: Pair = Pair::new(t(96.0, 0.005, 245.0), t(27.0, 0.018, 245.0));
pub const BG_SOFT_2: Pair = Pair::new(t(93.0, 0.007, 245.0), t(31.0, 0.02, 245.0));
pub const BG_SOFT_3: Pair = Pair::new(t(90.0, 0.009, 245.0), t(35.5, 0.022, 245.0));
pub const BG_FIELD: Pair = Pair::new(t(95.2, 0.005, 245.0), t(32.5, 0.021, 245.0));
pub const BG_HOVER: Pair = Pair::new(
    t(22.0, 0.018, 245.0).alpha(0.05),
    t(97.0, 0.01, 85.0).alpha(0.06),
);
pub const BG_CURRENT: Pair = Pair::new(t(90.6, 0.009, 245.0), t(31.0, 0.02, 245.0));
pub const FG: Pair = Pair::new(t(22.0, 0.018, 245.0), t(95.0, 0.01, 85.0));
pub const FG_MUTED: Pair = Pair::new(t(46.0, 0.02, 240.0), t(75.0, 0.014, 235.0));
pub const BORDER: Pair = Pair::new(t(91.0, 0.007, 245.0), t(31.0, 0.018, 245.0));
pub const BORDER_STRONG: Pair = Pair::new(t(83.0, 0.011, 245.0), t(41.0, 0.02, 245.0));
pub const BORDER_FIELD: Pair = Pair::new(t(55.0, 0.02, 240.0), t(63.0, 0.02, 240.0));
pub const INK: Pair = Pair::new(t(26.0, 0.022, 245.0), t(95.0, 0.012, 85.0));
pub const ON_INK: Pair = Pair::new(t(98.0, 0.008, 85.0), t(21.0, 0.016, 245.0));
/// The lit door of Bate's mark: the fill of the one thing on a screen that is the person's move.
pub const LIT: Pair = Pair::new(t(82.0, 0.155, 76.0), t(80.5, 0.15, 74.0));
pub const ON_LIT: Pair = Pair::new(t(22.0, 0.018, 245.0), t(20.0, 0.016, 245.0));
pub const BUBBLE_USER: Pair = Pair::new(t(28.0, 0.03, 245.0), t(34.0, 0.032, 245.0));
pub const ON_BUBBLE_USER: Pair = Pair::new(t(97.0, 0.01, 85.0), t(95.0, 0.01, 85.0));
/// What is selected in a text: a middle tone, to be seen on the page and on the person's bubble.
pub const SELECTION: Pair = Pair::new(
    t(62.0, 0.09, 240.0).alpha(0.4),
    t(66.0, 0.09, 240.0).alpha(0.42),
);
pub const ACCENT: Pair = Pair::new(t(26.0, 0.022, 245.0), t(95.0, 0.012, 85.0));
pub const DANGER: Pair = Pair::new(t(51.0, 0.19, 27.0), t(74.0, 0.15, 22.0));
pub const ON_DANGER: Pair = Pair::new(t(100.0, 0.0, 0.0), t(17.5, 0.015, 245.0));
pub const WARN: Pair = Pair::new(t(47.0, 0.11, 60.0), t(84.0, 0.13, 78.0));
pub const WARN_SOFT: Pair = Pair::new(t(96.6, 0.03, 84.0), t(26.0, 0.026, 74.0));
pub const MARK: Pair = Pair::new(t(72.0, 0.165, 68.0), t(82.0, 0.15, 76.0));
pub const DIFF_ADD: Pair = Pair::new(t(94.0, 0.05, 155.0), t(29.0, 0.045, 155.0));
pub const DIFF_DEL: Pair = Pair::new(t(94.0, 0.04, 25.0), t(29.5, 0.055, 25.0));
pub const PAGE: Pair = Pair::same(t(100.0, 0.0, 0.0));
pub const QR_FG: Pair = Pair::same(t(22.0, 0.018, 245.0));
pub const SCRIM: Pair = Pair::new(
    t(15.0, 0.01, 245.0).alpha(0.35),
    t(10.0, 0.01, 245.0).alpha(0.6),
);

/// Every colour token, under the name `tokens.css` gives it (without the dashes in front).
pub const COLOR_TOKENS: &[(&str, Pair)] = &[
    ("bg", BG),
    ("bg-side", BG_SIDE),
    ("bg-raised", BG_RAISED),
    ("bg-card", BG_CARD),
    ("bg-soft", BG_SOFT),
    ("bg-soft-2", BG_SOFT_2),
    ("bg-soft-3", BG_SOFT_3),
    ("bg-field", BG_FIELD),
    ("bg-hover", BG_HOVER),
    ("bg-current", BG_CURRENT),
    ("fg", FG),
    ("fg-muted", FG_MUTED),
    ("border", BORDER),
    ("border-strong", BORDER_STRONG),
    ("border-field", BORDER_FIELD),
    ("ink", INK),
    ("on-ink", ON_INK),
    ("lit", LIT),
    ("on-lit", ON_LIT),
    ("bubble-user", BUBBLE_USER),
    ("on-bubble-user", ON_BUBBLE_USER),
    ("accent", ACCENT),
    ("danger", DANGER),
    ("on-danger", ON_DANGER),
    ("warn", WARN),
    ("warn-soft", WARN_SOFT),
    ("mark", MARK),
    ("diff-add", DIFF_ADD),
    ("diff-del", DIFF_DEL),
    ("page", PAGE),
    ("qr-fg", QR_FG),
    ("scrim", SCRIM),
];

/// Syntax highlight colors matching weft's default Zinc light & dark themes.
pub const CODE_PLAIN: (u32, u32) = (0x18181B, 0xE4E4E7);
pub const CODE_KEYWORD: (u32, u32) = (0x9333EA, 0xC084FC);
pub const CODE_STRING: (u32, u32) = (0x047857, 0x6EE7B7);
pub const CODE_NUMBER: (u32, u32) = (0xC2410C, 0xFDBA74);
pub const CODE_COMMENT: (u32, u32) = (0x52525B, 0xA1A1AA);
pub const CODE_FUNCTION: (u32, u32) = (0x1D4ED8, 0x93C5FD);
pub const CODE_TYPE: (u32, u32) = (0x0E7490, 0x67E8F9);
pub const CODE_ADDED: (u32, u32) = (0x127034, 0x4ADE80);
pub const CODE_REMOVED: (u32, u32) = (0xB91C1C, 0xFCA5A5);

pub const SPACE_0: f32 = 2.0;
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 24.0;
pub const SPACE_6: f32 = 40.0;

/// Inside a card: from a name to the words under it.
pub const NAME_GAP: f32 = SPACE_1;
/// Inside a card: from one part (the name with its words, a field, a box, the buttons) to the next.
pub const PART_GAP: f32 = SPACE_3;

pub const RADIUS_S: f32 = 4.0;
pub const RADIUS_M: f32 = 8.0;
pub const RADIUS_L: f32 = 12.0;
pub const RADIUS_BUBBLE: f32 = 16.0;
/// The message box: the corner of a round button (`FIELD_H / 2`) with `SPACE_2` round it.
pub const RADIUS_BOX: f32 = 24.0;
pub const RADIUS_PILL: f32 = 999.0;

pub const CONTROL_H: f32 = 30.0;
/// A field and the buttons beside it: the kit's control height.
pub const FIELD_H: f32 = 32.0;
pub const CONTROL_H_SMALL: f32 = 26.0;
pub const ROW_H: f32 = 36.0;
pub const ROW_H_L: f32 = 40.0;
pub const HEAD_H: f32 = 52.0;
pub const TITLEBAR_H: f32 = 40.0;
/// The window's first bar, with its own buttons: the sidebar's, the header of a chat and the head
/// of its panel are each as high, so that all stand on one line.
pub const WINDOW_BAR_H: f32 = TITLEBAR_H + 2.0 * SPACE_2;
pub const AVATAR: f32 = 20.0;
pub const AVATAR_CHAT: f32 = 24.0;
pub const ICON: f32 = 16.0;
pub const SIDE_W: f32 = 264.0;
/// Below this window width the sidebar is a drawer, opened from the page's header.
pub const DRAWER_W: f32 = 760.0;
/// The least the name of a row is given before the row's control or buttons go under it.
pub const NAME_MIN_W: f32 = 180.0;
pub const THREAD_W: f32 = 720.0;
pub const CHAT_W: f32 = 880.0;
pub const POPOVER_W: f32 = 300.0;
pub const CHIP_W: f32 = 180.0;
pub const NAV_W: f32 = 168.0;
pub const TIP_W: f32 = 240.0;
/// `--tracking-head`, in em: the space after each letter of a page's title, a heading in a reply and
/// the greeting.
pub const TRACKING_HEAD: f32 = -0.01;
pub const SWITCH_W: f32 = 28.0;
pub const SWITCH_H: f32 = 16.0;
pub const CONTROL_W: f32 = 220.0;
pub const CONTROL_W_SHORT: f32 = 112.0;

pub const SIZE_GREETING: f32 = 36.0;
pub const LEADING_GREETING: f32 = 44.0;
pub const SIZE_BUBBLE: f32 = 14.0;
pub const LEADING_BUBBLE: f32 = 22.0;
pub const SIZE_SMALL: f32 = 12.0;
pub const SIZE_UI: f32 = 13.0;
pub const SIZE_TITLE: f32 = 14.0;
pub const SIZE_HEAD: f32 = 15.0;
pub const SIZE_DISPLAY: f32 = 24.0;
pub const LEADING: f32 = 18.0;
pub const LEADING_HEAD: f32 = 20.0;
pub const LEADING_DISPLAY: f32 = 32.0;
/// What a bot says: as large as what the person said to it (`SIZE_BUBBLE`).
pub const SIZE_CHAT: f32 = 14.0;
/// `code, pre`: `max(.92em, var(--size-small))` in a reply's text.
pub const SIZE_CODE: f32 = 0.92 * SIZE_CHAT;
pub const LEADING_CHAT: f32 = 22.0;
pub const SIZE_CHAT_HEAD: f32 = 16.0;
pub const LEADING_CHAT_HEAD: f32 = 24.0;
pub const LEADING_SMALL: f32 = 18.0;
pub const WEIGHT_STRONG: u16 = 600;
/// How tall a long message of the person's is before it is cut: eight lines and a step
/// (`.bubble.folded`).
pub const BUBBLE_FOLDED_H: f32 = 8.0 * LEADING_BUBBLE + SPACE_2;

/// Every size token in px, under the name `tokens.css` gives it.
pub const SIZE_TOKENS: &[(&str, f32)] = &[
    ("space-0", SPACE_0),
    ("space-1", SPACE_1),
    ("space-2", SPACE_2),
    ("space-3", SPACE_3),
    ("space-4", SPACE_4),
    ("space-5", SPACE_5),
    ("space-6", SPACE_6),
    ("radius-s", RADIUS_S),
    ("radius-m", RADIUS_M),
    ("radius-l", RADIUS_L),
    ("radius-bubble", RADIUS_BUBBLE),
    ("radius-box", RADIUS_BOX),
    ("radius-pill", RADIUS_PILL),
    ("control-h", CONTROL_H),
    ("control-h-small", CONTROL_H_SMALL),
    ("row-h", ROW_H),
    ("row-h-l", ROW_H_L),
    ("head-h", HEAD_H),
    ("titlebar-h", TITLEBAR_H),
    ("avatar", AVATAR),
    ("avatar-chat", AVATAR_CHAT),
    ("icon", ICON),
    ("side-w", SIDE_W),
    ("thread-w", THREAD_W),
    ("chat-w", CHAT_W),
    ("popover-w", POPOVER_W),
    ("chip-w", CHIP_W),
    ("nav-w", NAV_W),
    ("tip-w", TIP_W),
    ("switch-w", SWITCH_W),
    ("switch-h", SWITCH_H),
    ("control-w", CONTROL_W),
    ("control-w-short", CONTROL_W_SHORT),
    ("size-greeting", SIZE_GREETING),
    ("leading-greeting", LEADING_GREETING),
    ("size-bubble", SIZE_BUBBLE),
    ("leading-bubble", LEADING_BUBBLE),
    ("size-small", SIZE_SMALL),
    ("size-ui", SIZE_UI),
    ("size-title", SIZE_TITLE),
    ("size-head", SIZE_HEAD),
    ("size-display", SIZE_DISPLAY),
    ("leading", LEADING),
    ("leading-head", LEADING_HEAD),
    ("leading-display", LEADING_DISPLAY),
    ("size-chat", SIZE_CHAT),
    ("leading-chat", LEADING_CHAT),
    ("size-chat-head", SIZE_CHAT_HEAD),
    ("leading-chat-head", LEADING_CHAT_HEAD),
    ("leading-small", LEADING_SMALL),
];

/// Seconds: `--fast`, `--slow`, `--spin`, `--beat`.
pub const FAST: f32 = 0.1;
pub const SLOW: f32 = 0.18;
/// How long what opens or shuts takes to get to its height, in the window alone.
pub const UNFOLD: f32 = 0.24;
pub const SPIN: f32 = 0.9;
pub const BEAT: f32 = 1.4;

/// The colours of one scheme, by the names the components use.
#[derive(Debug, Clone, PartialEq)]
pub struct Tokens {
    pub scheme: Scheme,
    pub bg: Color,
    pub bg_side: Color,
    pub bg_raised: Color,
    pub bg_card: Color,
    pub bg_soft: Color,
    pub bg_soft_2: Color,
    pub bg_soft_3: Color,
    pub bg_field: Color,
    pub bg_hover: Color,
    pub bg_current: Color,
    pub fg: Color,
    pub fg_muted: Color,
    pub border: Color,
    pub border_strong: Color,
    pub border_field: Color,
    pub ink: Color,
    pub on_ink: Color,
    pub lit: Color,
    pub on_lit: Color,
    pub bubble_user: Color,
    pub on_bubble_user: Color,
    pub accent: Color,
    pub danger: Color,
    pub on_danger: Color,
    pub warn: Color,
    pub warn_soft: Color,
    pub mark: Color,
    pub diff_add: Color,
    pub diff_del: Color,
    pub page: Color,
    pub scrim: Color,
}

impl Tokens {
    pub fn of(scheme: Scheme) -> Tokens {
        Tokens::painted(scheme, &crate::palettes::ALL[crate::palettes::chosen()])
    }

    /// The colours of `scheme` in `set`.
    pub fn painted(scheme: Scheme, set: &crate::palettes::Set) -> Tokens {
        let mut k = Tokens::plain(scheme);
        set.paint(&mut k);
        k
    }

    fn plain(scheme: Scheme) -> Tokens {
        Tokens {
            scheme,
            bg: BG.of(scheme),
            bg_side: BG_SIDE.of(scheme),
            bg_raised: BG_RAISED.of(scheme),
            bg_card: BG_CARD.of(scheme),
            bg_soft: BG_SOFT.of(scheme),
            bg_soft_2: BG_SOFT_2.of(scheme),
            bg_soft_3: BG_SOFT_3.of(scheme),
            bg_field: BG_FIELD.of(scheme),
            bg_hover: BG_HOVER.of(scheme),
            bg_current: BG_CURRENT.of(scheme),
            fg: FG.of(scheme),
            fg_muted: FG_MUTED.of(scheme),
            border: BORDER.of(scheme),
            border_strong: BORDER_STRONG.of(scheme),
            border_field: BORDER_FIELD.of(scheme),
            ink: INK.of(scheme),
            on_ink: ON_INK.of(scheme),
            lit: LIT.of(scheme),
            on_lit: ON_LIT.of(scheme),
            bubble_user: BUBBLE_USER.of(scheme),
            on_bubble_user: ON_BUBBLE_USER.of(scheme),
            accent: ACCENT.of(scheme),
            danger: DANGER.of(scheme),
            on_danger: ON_DANGER.of(scheme),
            warn: WARN.of(scheme),
            warn_soft: WARN_SOFT.of(scheme),
            mark: MARK.of(scheme),
            diff_add: DIFF_ADD.of(scheme),
            diff_del: DIFF_DEL.of(scheme),
            page: PAGE.of(scheme),
            scrim: SCRIM.of(scheme),
        }
    }

    /// The colours of what lies on the window's ground beside a sheet (the panel, the changes, a
    /// shown file): the ground is the page, a card on it has the sheet's tone, and in light the
    /// fills are a step darker, to be seen on it.
    pub fn on_ground(&self) -> Tokens {
        let mut k = self.clone();
        k.bg = self.bg_side;
        k.bg_card = self.bg;
        if !self.scheme.is_dark() {
            k.bg_soft = self.bg_soft_2;
            k.bg_soft_2 = self.bg_soft_3;
            // The same step once more, or a button pointed at would keep its fill.
            k.bg_soft_3 = self.bg_soft_3.mix(self.fg, 0.05);
        }
        k
    }

    /// The fill of a button, and of a tile or well: `--fill` on a sheet.
    pub fn fill(&self) -> Color {
        self.bg_soft
    }

    pub fn fill_hover(&self) -> Color {
        self.bg_soft_2
    }

    /// The inside of a field while it is written in or, a select's, pointed at: a step on from
    /// `bg_field`, which in dark is already past a tile's fill so as to be seen in a dialog.
    pub fn field_active(&self) -> Color {
        if self.scheme.is_dark() {
            self.bg_soft_3.mix(self.fg, 0.04)
        } else {
            self.bg_soft_2
        }
    }

    /// `--fill` on a tile, a well or anything raised: one step up from the surface it is on.
    pub fn tile_fill(&self) -> Color {
        self.bg_soft_2
    }

    pub fn tile_fill_hover(&self) -> Color {
        self.bg_soft_3
    }
}

/// The one thin line round what floats over other content (`--shadow-2`: a menu, a popover, a
/// dialog, the palette). Nothing in the window casts a shadow.
pub fn edge(scheme: Scheme) -> Vec<Shadow> {
    let tone = match scheme {
        Scheme::Light => t(22.0, 0.018, 245.0),
        Scheme::Dark => t(97.0, 0.01, 85.0),
    };
    vec![Shadow::new(0.0, 0.0, 0.0, 1.0, tone.alpha(0.12).color())]
}

/// The message box while files are held over the chat: a ring of the accent, two px wide, in
/// place of its own (`.chat.dropping .composer`).
pub fn shadow_dropping(accent: Color) -> Vec<Shadow> {
    vec![Shadow::new(0.0, 0.0, 0.0, 2.0, accent)]
}

fn hex(pair: (u32, u32), scheme: Scheme) -> Color {
    Color::hex(if scheme.is_dark() { pair.1 } else { pair.0 })
}

/// The weft theme every screen of the window reads: Bate's tokens under weft's names.
pub fn theme(scheme: Scheme) -> Theme {
    let k = Tokens::of(scheme);
    let mut t = Theme::for_scheme(scheme);
    let size = |size, line| TextSize { size, line };

    let c = &mut t.colors;
    c.page = k.bg;
    c.raised = k.bg_raised;
    c.sunken = k.bg_soft;
    c.overlay = k.bg_raised;
    c.text_strong = k.fg;
    c.text_body = k.fg;
    c.text_muted = k.fg_muted;
    c.text_faint = k.fg_muted;
    c.on_accent = k.on_ink;
    c.line = k.border;
    c.line_strong = k.border_strong;
    c.accent = k.accent;
    c.accent_hover = k.accent.mix(k.on_ink, 0.14);
    c.danger = k.danger;
    c.warning = k.warn;
    // Keep weft's native emerald green success token (Zinc light #059669 / dark #34D399).
    c.focus_ring = k.accent;
    c.selection = SELECTION.of(scheme);

    t.spacing.s1 = SPACE_1;
    t.spacing.s2 = SPACE_2;
    t.spacing.s3 = SPACE_3;
    t.spacing.s4 = SPACE_4;
    t.spacing.s5 = SPACE_5;
    t.spacing.s6 = SPACE_6;

    t.radii.small = RADIUS_S;
    t.radii.medium = RADIUS_M;
    t.radii.large = RADIUS_L;
    t.radii.pill = RADIUS_PILL;

    t.text.xs = size(SIZE_SMALL, LEADING_SMALL);
    // What a reply's Markdown draws code and tables in (the page sets code at `.92em` of a reply's
    // text, on the line of the text): a code block's line is this one and two more.
    t.text.sm = size(SIZE_CODE, LEADING_CHAT - 2.0);
    t.text.md = size(SIZE_CHAT, LEADING_CHAT);
    t.text.lg = size(SIZE_CHAT_HEAD, LEADING_CHAT_HEAD);
    t.text.xl = size(SIZE_DISPLAY, LEADING_DISPLAY);
    // What a menu's rows, a select's button and list, and a tooltip are set in: the page's own
    // `--size-ui` for the first two and `--size-small` for the tip.
    t.text.menu = SIZE_UI;
    t.text.select = SIZE_UI;
    t.text.tooltip = SIZE_SMALL;
    t.text.weight.medium = 500;
    t.text.weight.semibold = WEIGHT_STRONG;
    t.text.weight.bold = WEIGHT_STRONG;

    t.motion.fast = FAST;
    t.motion.normal = SLOW;
    t.motion.slow = SLOW;
    t.motion.spring_snappy = SpringSpec {
        stiffness: 320.0,
        damping: 28.0,
    };

    // Nothing casts a shadow. The kit makes its dim behind a dialog from the colour of `high`, so
    // that one keeps a colour, and lies whole under the box it is of.
    let none = Shadow::new(0.0, 0.0, 0.0, 0.0, Color::TRANSPARENT);
    t.shadows.low = none;
    t.shadows.mid = none;
    t.shadows.high = Shadow {
        color: k
            .scrim
            .with_alpha(if scheme.is_dark() { 0.3 } else { 0.18 }),
        ..none
    };

    t.scrollbar.thumb = k.bg_soft_3;
    t.scrollbar.thumb_active = k.border_field;
    t.scrollbar.track = Color::TRANSPARENT;
    // A bar is there while a person scrolls, not each time the pointer comes over a list.
    t.scrollbar.on_scroll_only = true;

    let p = &mut t.prose;
    p.gap = SPACE_2;
    p.h1 = size(SIZE_CHAT_HEAD, LEADING_CHAT_HEAD);
    p.h2 = size(SIZE_CHAT_HEAD, LEADING_CHAT_HEAD);
    p.h3 = size(SIZE_CHAT, LEADING_CHAT);
    p.h4 = size(SIZE_CHAT, LEADING_CHAT);
    p.h5 = size(SIZE_CHAT, LEADING_CHAT);
    p.h6 = size(SIZE_CHAT, LEADING_CHAT);
    p.heading_weight = WEIGHT_STRONG;
    // A heading's and a rule's margin is what the page's is beyond the step between two blocks:
    // the page's margins collapse into the neighbour's, the engine's add to the gap.
    p.heading_margin = [Margin::new(SPACE_4 - SPACE_2, 0.0); 6];
    // `.bubble :is(h1, h2)` has `letter-spacing: var(--tracking-head)` (em, of its own size); the
    // other headings of a reply have none.
    let tracked = SIZE_CHAT_HEAD * TRACKING_HEAD;
    p.heading_tracking = [tracked, tracked, 0.0, 0.0, 0.0, 0.0];
    p.rule_margin = Margin::new(SPACE_4 - SPACE_2, SPACE_4 - SPACE_2);
    p.quote_pad_x = SPACE_3;
    p.quote_pad_y = SPACE_2;
    p.quote_text = Some(k.fg_muted);
    p.code_pad_x = SPACE_4;
    p.code_pad_y = SPACE_3;
    p.cell_text = Some(size(SIZE_CHAT, LEADING_CHAT));
    p.cell_pad = Edges {
        top: SPACE_1,
        right: SPACE_5,
        bottom: SPACE_1,
        // No line goes down beside a column: its words start on the edge of the text round it.
        left: 0.0,
    };

    let code = &mut t.code;
    code.surface = k.bg_soft;
    code.strip = k.bg_soft;
    code.plain = hex(CODE_PLAIN, scheme);
    code.keyword = hex(CODE_KEYWORD, scheme);
    code.string = hex(CODE_STRING, scheme);
    code.number = hex(CODE_NUMBER, scheme);
    code.comment = hex(CODE_COMMENT, scheme);
    code.function = hex(CODE_FUNCTION, scheme);
    code.ty = hex(CODE_TYPE, scheme);
    code.punctuation = hex(CODE_PLAIN, scheme);
    code.added = hex(CODE_ADDED, scheme);
    code.removed = hex(CODE_REMOVED, scheme);
    t
}
