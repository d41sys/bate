//! The Solar Linear signs the window draws: 16 px, a 1.8 px line, in the colour of the words
//! beside them (`solar_icons_data`, generated from `@iconify-json/solar`).

use std::sync::LazyLock;
use weft::{Color, ColorExt, El, Icon, el, icon};

use crate::solar_icons_data::{SOLAR_GLYPHS, SOLAR_STROKE};
use crate::tokens::ICON;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    ArrowUp,
    Stop,
    Folder,
    NewConversation,
    ChevronRight,
    ChevronDown,
    Circle,
    CircleDot,
    CircleCheck,
    CircleAlert,
    Copy,
    Inbox,
    Clock,
    X,
    Retry,
    Pencil,
    Fork,
    Speaker,
    Plus,
    Check,
    Pin,
    Bookmark,
    /// Filled: what it is on is kept.
    BookmarkFull,
    Ellipsis,
    Eye,
    EyeOff,
    Paperclip,
    Gear,
    Blocks,
    CalendarClock,
    ArrowDown,
    ChevronUp,
    FileText,
    ListChecks,
    Search,
    PenLine,
    Mic,
    External,
    ChevronLeft,
    Cpu,
    Bell,
    Bolt,
    Command,
    Devices,
    Info,
    Panel,
    Table,
}

const ALL: &[Glyph] = &[
    Glyph::ArrowUp,
    Glyph::Stop,
    Glyph::Folder,
    Glyph::NewConversation,
    Glyph::ChevronRight,
    Glyph::ChevronDown,
    Glyph::Circle,
    Glyph::CircleDot,
    Glyph::CircleCheck,
    Glyph::CircleAlert,
    Glyph::Copy,
    Glyph::Inbox,
    Glyph::Clock,
    Glyph::X,
    Glyph::Retry,
    Glyph::Pencil,
    Glyph::Fork,
    Glyph::Speaker,
    Glyph::Plus,
    Glyph::Check,
    Glyph::Pin,
    Glyph::Bookmark,
    Glyph::BookmarkFull,
    Glyph::Ellipsis,
    Glyph::Eye,
    Glyph::EyeOff,
    Glyph::Paperclip,
    Glyph::Gear,
    Glyph::Blocks,
    Glyph::CalendarClock,
    Glyph::ArrowDown,
    Glyph::ChevronUp,
    Glyph::FileText,
    Glyph::ListChecks,
    Glyph::Search,
    Glyph::PenLine,
    Glyph::Mic,
    Glyph::External,
    Glyph::ChevronLeft,
    Glyph::Cpu,
    Glyph::Bell,
    Glyph::Bolt,
    Glyph::Command,
    Glyph::Devices,
    Glyph::Info,
    Glyph::Panel,
    Glyph::Table,
];

impl Glyph {
    fn name(self) -> &'static str {
        match self {
            Glyph::ArrowUp => "arrow-up",
            Glyph::Stop => "stop",
            Glyph::Folder => "folder",
            Glyph::NewConversation => "new-conversation",
            Glyph::ChevronRight => "chevron-right",
            Glyph::ChevronDown => "chevron-down",
            Glyph::Circle => "circle",
            Glyph::CircleDot => "circle-dot",
            Glyph::CircleCheck => "circle-check",
            Glyph::CircleAlert => "circle-alert",
            Glyph::Copy => "copy",
            Glyph::Inbox => "inbox",
            Glyph::Clock => "clock",
            Glyph::X => "x",
            Glyph::Retry => "rotate-ccw",
            Glyph::Pencil => "pencil",
            Glyph::Fork => "git-fork",
            Glyph::Speaker => "volume-2",
            Glyph::Plus => "plus",
            Glyph::Check => "check",
            Glyph::Pin => "pin",
            Glyph::Bookmark => "bookmark",
            Glyph::BookmarkFull => "bookmark-full",
            Glyph::Ellipsis => "ellipsis",
            Glyph::Eye => "eye",
            Glyph::EyeOff => "eye-off",
            Glyph::Paperclip => "paperclip",
            Glyph::Gear => "settings",
            Glyph::Blocks => "blocks",
            Glyph::CalendarClock => "calendar-clock",
            Glyph::ArrowDown => "arrow-down",
            Glyph::ChevronUp => "chevron-up",
            Glyph::FileText => "file-text",
            Glyph::ListChecks => "list-checks",
            Glyph::Search => "search",
            Glyph::PenLine => "pen-line",
            Glyph::Mic => "mic",
            Glyph::External => "external-link",
            Glyph::ChevronLeft => "chevron-left",
            Glyph::Cpu => "cpu",
            Glyph::Bell => "bell",
            Glyph::Bolt => "bolt",
            Glyph::Command => "command",
            Glyph::Devices => "devices",
            Glyph::Info => "info",
            Glyph::Panel => "panel",
            Glyph::Table => "table",
        }
    }

    fn body(self) -> &'static str {
        // A stop is a filled square: the set's outline reads as a box to tick.
        if self == Glyph::Stop {
            return "<rect x=\"5.5\" y=\"5.5\" width=\"13\" height=\"13\" rx=\"2.5\" fill=\"#000\"/>";
        }
        // The set has no window with a panel at its right: drawn in the set's own line.
        if self == Glyph::Panel {
            return "<rect x=\"2.5\" y=\"3.5\" width=\"19\" height=\"17\" rx=\"4\"/><path d=\"M15 3.5v17\"/>";
        }
        // Nor has it a table that is not a piece of furniture.
        if self == Glyph::Table {
            return "<rect x=\"2.5\" y=\"3.5\" width=\"19\" height=\"17\" rx=\"4\"/><path d=\"M2.5 9.5h19M2.5 15h19M9.5 9.5v11\"/>";
        }
        let name = match self {
            Glyph::BookmarkFull => Glyph::Bookmark.name(),
            _ => self.name(),
        };
        SOLAR_GLYPHS
            .iter()
            .find_map(|(k, v)| (*k == name).then_some(*v))
            .expect("every Glyph is generated in solar_icons_data")
    }

    fn svg(self) -> String {
        let fill = match self {
            Glyph::BookmarkFull => "#000",
            _ => "none",
        };
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"{fill}\" \
             stroke=\"#000\" stroke-width=\"{SOLAR_STROKE}\" stroke-linecap=\"round\" \
             stroke-linejoin=\"round\">{}</svg>",
            self.body()
        )
    }

    pub(crate) fn drawn(self) -> Icon {
        static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
            ALL.iter()
                .map(|g| Icon::from_svg(g.name(), &g.svg()).expect("a Solar drawing is valid SVG"))
                .collect()
        });
        let at = ALL.iter().position(|g| *g == self).expect("in ALL");
        SET[at].clone()
    }
}

impl From<Glyph> for Icon {
    fn from(glyph: Glyph) -> Icon {
        glyph.drawn()
    }
}

/// The sign as an element of `size` px, tinted `color`.
pub fn sign<S>(glyph: Glyph, size: f32, color: Color) -> El<S> {
    icon(glyph.drawn()).size(size).color(color).el()
}

/// The sign at the size of every icon (`--icon`).
pub fn sign_icon<S>(glyph: Glyph, color: Color) -> El<S> {
    sign(glyph, ICON, color)
}

/// Bate's mark, a lowercase b with a lit doorway, `size` px square: the shape and the colours of
/// `window/icons/make.sh`, which are the same in light and in dark.
pub fn mark<S>(size: f32) -> El<S> {
    /// The two shapes, each in the middle of the square at 0.88 of it.
    static SHAPES: LazyLock<[Icon; 2]> = LazyLock::new(|| {
        let of = |name: &str, d: &str| {
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1024 1024\"><g \
                 transform=\"translate(512 512) scale(0.88) translate(-514.5 -510)\"><path \
                 d=\"{d}\" fill=\"currentColor\"/></g></svg>"
            );
            Icon::from_svg(name, &svg).expect("the mark is a valid SVG")
        };
        [
            of(
                "bate-letter",
                "M232 226A90 90 0 0 1 412 226V384C448 364 489 354 532 354C680 354 797 471 797 \
                 619S680 884 532 884H322A90 90 0 0 1 232 794Z",
            ),
            of(
                "bate-door",
                "M426 742V606A106 106 0 0 1 638 606V742A28 28 0 0 1 610 770H454A28 28 0 0 1 426 \
                 742Z",
            ),
        ]
    });
    let layer = |shape: &Icon, color| {
        icon(shape.clone())
            .size(size)
            .color(color)
            .el()
            .absolute()
            .left(0.0)
            .top(0.0)
    };
    el().size(size, size)
        .shrink(0.0)
        .radius(size * 230.0 / 1024.0)
        .linear_gradient(
            180.0,
            [(0.0, Color::hex(0x2B_3742)), (1.0, Color::hex(0x13_1A21))],
        )
        .child(layer(&SHAPES[0], Color::hex(0xF7_F1E6)))
        .child(layer(&SHAPES[1], Color::hex(0xFB_AE3C)))
}
