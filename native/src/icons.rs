//! The signs the window draws: 16 px, a 1.75 px line, in the colour of the words beside them.

use std::sync::LazyLock;
use weft::{Color, El, Icon, icon};

use crate::tokens::{ICON, Tokens};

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
        }
    }

    fn body(self) -> &'static str {
        match self {
            Glyph::ArrowUp => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
            Glyph::Stop => r##"<rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="#000"/>"##,
            Glyph::Folder => {
                r#"<path d="M3.5 7.5a2 2 0 0 1 2-2H9l2 2.5h7.5a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>"#
            }
            Glyph::NewConversation => {
                r##"<path d="M12 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-6" fill="#000" fill-opacity="0.16"/><path d="M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z"/>"##
            }
            Glyph::ChevronRight => r#"<path d="M9 6l6 6-6 6"/>"#,
            Glyph::ChevronDown => r#"<path d="M6 9l6 6 6-6"/>"#,
            Glyph::Circle => r#"<circle cx="12" cy="12" r="9"/>"#,
            Glyph::CircleDot => {
                r##"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3" fill="#000"/>"##
            }
            Glyph::CircleCheck => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M8.5 12.5l2.5 2.5 4.5-5"/>"#
            }
            Glyph::CircleAlert => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M12 7.5v5M12 16.2h.01"/>"#
            }
            Glyph::Copy => {
                r#"<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2"/>"#
            }
            Glyph::Inbox => {
                r#"<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#
            }
            Glyph::Clock => r#"<circle cx="12" cy="12" r="10"/><path d="M12 6v6l4 2"/>"#,
            Glyph::X => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
            Glyph::Retry => {
                r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#
            }
            Glyph::Pencil => {
                r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>"#
            }
            Glyph::Fork => {
                r#"<circle cx="12" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><circle cx="18" cy="6" r="3"/><path d="M18 9v2c0 .6-.4 1-1 1H7c-.6 0-1-.4-1-1V9"/><path d="M12 12v3"/>"#
            }
            Glyph::Speaker => {
                r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#
            }
            Glyph::Plus => r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#,
            Glyph::Check => r#"<path d="M20 6 9 17l-5-5"/>"#,
            Glyph::Pin => {
                r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#
            }
            Glyph::Ellipsis => {
                r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#
            }
            Glyph::Eye => {
                r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#
            }
            Glyph::EyeOff => {
                r#"<path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/>"#
            }
            Glyph::Paperclip => {
                r#"<path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551"/>"#
            }
            Glyph::Gear => {
                r#"<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/><circle cx="12" cy="12" r="3"/>"#
            }
            Glyph::Blocks => {
                r#"<path d="M10 22V7a1 1 0 0 0-1-1H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5a1 1 0 0 0-1-1H2"/><rect x="14" y="2" width="8" height="8" rx="1"/>"#
            }
            Glyph::CalendarClock => {
                r#"<path d="M16 2v3"/><path d="M17 15.5v1.7l1 .625"/><path d="M21 8.936V5a2 2 0 00-2-2H5a2 2 0 00-2 2v14a2 2 0 002 2h3.935"/><path d="M3 9h9.873"/><path d="M8 2v3"/><circle cx="17" cy="17" r="5"/>"#
            }
            Glyph::ArrowDown => r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#,
            Glyph::ChevronUp => r#"<path d="m18 15-6-6-6 6"/>"#,
            Glyph::FileText => {
                r#"<path d="M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z"/><path d="M14 2v5a1 1 0 0 0 1 1h5"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>"#
            }
            Glyph::ListChecks => {
                r#"<path d="M13 5h8"/><path d="M13 12h8"/><path d="M13 19h8"/><path d="m3 17 2 2 4-4"/><path d="m3 7 2 2 4-4"/>"#
            }
            Glyph::Search => r#"<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>"#,
            Glyph::PenLine => {
                r#"<path d="M13 21h8"/><path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>"#
            }
            Glyph::Mic => {
                r#"<path d="M12 19v3"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><rect x="9" y="2" width="6" height="13" rx="3"/>"#
            }
        }
    }

    fn svg(self) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" \
             stroke=\"#000\" stroke-width=\"1.75\" stroke-linecap=\"round\" \
             stroke-linejoin=\"round\">{}</svg>",
            self.body()
        )
    }

    fn drawn(self) -> Icon {
        static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
            ALL.iter()
                .map(|g| Icon::from_svg(g.name(), &g.svg()).expect("a drawing is valid SVG"))
                .collect()
        });
        let at = ALL.iter().position(|g| *g == self).expect("in ALL");
        SET[at].clone()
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

// ---- Two-tone sidebar shelf marks (`ShelfIcons.ts`, matching `d41sys/ours`) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shelf {
    Activity,
    Project,
    Addons,
    Settings,
}

const SHELVES: &[Shelf] = &[
    Shelf::Activity,
    Shelf::Project,
    Shelf::Addons,
    Shelf::Settings,
];

impl Shelf {
    fn name(self) -> &'static str {
        match self {
            Shelf::Activity => "shelf-activity",
            Shelf::Project => "shelf-project",
            Shelf::Addons => "shelf-addons",
            Shelf::Settings => "shelf-settings",
        }
    }

    fn body(self, active: bool) -> String {
        let wash = if active {
            r##" fill="#000" fill-opacity="0.16""##
        } else {
            ""
        };
        match self {
            Shelf::Activity => format!(
                r#"<path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"{wash}/><path d="M22 12h-6l-2 3h-4l-2-3H2"/>"#
            ),
            Shelf::Project => format!(
                r#"<path d="M3.75 7.25a2 2 0 0 1 2-2h3.2a2 2 0 0 1 1.52.7l1.06 1.25a2 2 0 0 0 1.52.7h5.2a2 2 0 0 1 2 2v7.85a2 2 0 0 1-2 2H5.75a2 2 0 0 1-2-2z"{wash}/><path d="M3.75 10.4h16.5"/>"#
            ),
            Shelf::Addons => format!(
                r#"<path d="M10 22V7a1 1 0 0 0-1-1H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5a1 1 0 0 0-1-1H2"{wash}/><rect x="14" y="2" width="8" height="8" rx="1.5"{wash}/>"#
            ),
            Shelf::Settings => format!(
                r#"<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"{wash}/><circle cx="12" cy="12" r="3"/>"#
            ),
        }
    }

    fn svg(self, active: bool) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" \
             stroke=\"#000\" stroke-width=\"1.75\" stroke-linecap=\"round\" \
             stroke-linejoin=\"round\">{}</svg>",
            self.body(active)
        )
    }

    fn drawn(self, active: bool) -> Icon {
        static SET: LazyLock<Vec<(Icon, Icon)>> = LazyLock::new(|| {
            SHELVES
                .iter()
                .map(|s| {
                    let idle = Icon::from_svg(s.name(), &s.svg(false))
                        .expect("a shelf drawing is valid SVG");
                    let filled = Icon::from_svg(&format!("{}-active", s.name()), &s.svg(true))
                        .expect("an active shelf drawing is valid SVG");
                    (idle, filled)
                })
                .collect()
        });
        let at = SHELVES.iter().position(|s| *s == self).expect("in SHELVES");
        if active {
            SET[at].1.clone()
        } else {
            SET[at].0.clone()
        }
    }
}

/// Sidebar navigation mark: tints `k.fg` with a 16% inner wash when active, else `k.fg_muted`.
pub fn sign_shelf<S>(shelf: Shelf, active: bool, k: &Tokens) -> El<S> {
    let color = if active { k.fg } else { k.fg_muted };
    icon(shelf.drawn(active)).size(ICON).color(color).el()
}

// ---- 16x16 pixel-snapped starter marks (`StarterIcons.ts`, matching `d41sys/ours`) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarterMark {
    PlanTask,
    ExplainFile,
    ReviewChanges,
    WriteDraft,
}

const STARTERS: &[StarterMark] = &[
    StarterMark::PlanTask,
    StarterMark::ExplainFile,
    StarterMark::ReviewChanges,
    StarterMark::WriteDraft,
];

impl StarterMark {
    fn name(self) -> &'static str {
        match self {
            StarterMark::PlanTask => "starter-plan-task",
            StarterMark::ExplainFile => "starter-explain-file",
            StarterMark::ReviewChanges => "starter-review-changes",
            StarterMark::WriteDraft => "starter-write-draft",
        }
    }

    fn body(self) -> &'static str {
        match self {
            StarterMark::PlanTask => {
                r##"<path d="M2.25 4.25l1.5 1.5 2.75-3"/><rect x="2.5" y="9.5" width="4" height="4" rx="1.25" fill="#000" fill-opacity="0.16"/><path d="M9.5 4.5h4.5M9.5 11.5h4.5"/>"##
            }
            StarterMark::ExplainFile => {
                r##"<path d="M4.5 1.5h5l3 3v9a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-11a1 1 0 0 1 1-1z" fill="#000" fill-opacity="0.16"/><path d="M9.5 1.5v3h3"/><path d="M5.5 7.5h5M5.5 10.5h3.5"/>"##
            }
            StarterMark::ReviewChanges => {
                r##"<path d="M6.5 14.5h-3a1 1 0 0 1-1-1v-11a1 1 0 0 1 1-1h7a1 1 0 0 1 1 1v4.5"/><path d="M5 4.5h4M5 7.5h2.5"/><circle cx="11" cy="11" r="2.5" fill="#000" fill-opacity="0.16"/><path d="M12.85 12.85 14.5 14.5"/>"##
            }
            StarterMark::WriteDraft => {
                r##"<path d="M8.5 13.5h5"/><path d="M11.6 2.4a1.35 1.35 0 0 1 1.9 1.9l-7.2 7.2-2.8.8.8-2.8z" fill="#000" fill-opacity="0.16"/>"##
            }
        }
    }

    fn svg(self) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\" \
             stroke=\"#000\" stroke-width=\"1.2\" stroke-linecap=\"round\" \
             stroke-linejoin=\"round\">{}</svg>",
            self.body()
        )
    }

    fn drawn(self) -> Icon {
        static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
            STARTERS
                .iter()
                .map(|m| Icon::from_svg(m.name(), &m.svg()).expect("a starter mark is valid SVG"))
                .collect()
        });
        let at = STARTERS
            .iter()
            .position(|m| *m == self)
            .expect("in STARTERS");
        SET[at].clone()
    }
}

/// 16x16 pixel-snapped starter mark tinted `color`.
pub fn sign_starter<S>(mark: StarterMark, color: Color) -> El<S> {
    icon(mark.drawn()).size(ICON).color(color).el()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_shelf_and_starter_svg_parses() {
        for &g in ALL {
            let _ = g.drawn();
        }
        for &s in SHELVES {
            let _ = s.drawn(false);
            let _ = s.drawn(true);
        }
        for &m in STARTERS {
            let _ = m.drawn();
        }
    }
}
