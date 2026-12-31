//! Sets of colours to choose between. Each is the surfaces, words and main button of a whole
//! window, by day and by night; what warns, fails or was added keeps the one meaning of its colour.

use crate::tokens::{Tokens, Tone};
use std::sync::atomic::{AtomicUsize, Ordering};
use weft::Scheme;

const fn t(l: f32, c: f32, h: f32) -> Tone {
    Tone::new(l, c, h)
}

/// The colours of one scheme that a set changes, by their names in [`Tokens`].
#[derive(Debug, Clone, Copy)]
pub struct Shades {
    pub bg: Tone,
    pub bg_side: Tone,
    pub bg_raised: Tone,
    pub bg_card: Tone,
    pub bg_soft: Tone,
    pub bg_soft_2: Tone,
    pub bg_soft_3: Tone,
    pub bg_field: Tone,
    pub bg_current: Tone,
    pub fg: Tone,
    pub fg_muted: Tone,
    pub border: Tone,
    pub border_strong: Tone,
    pub border_field: Tone,
    pub ink: Tone,
    pub on_ink: Tone,
    pub lit: Tone,
    pub on_lit: Tone,
    pub bubble_user: Tone,
    pub on_bubble_user: Tone,
    pub accent: Tone,
}

#[derive(Debug, Clone, Copy)]
pub struct Set {
    pub id: &'static str,
    pub name: &'static str,
    /// Light and dark; none for the colours of `tokens` themselves.
    pub shades: Option<(Shades, Shades)>,
}

pub const ALL: [Set; 9] = [
    Set {
        id: "zinc",
        name: "Zinc",
        shades: Some((
            Shades {
                bg: t(100.0, 0.0, 286.0),
                bg_side: t(96.4, 0.003, 286.0),
                bg_raised: t(100.0, 0.0, 286.0),
                bg_card: t(97.6, 0.002, 286.0),
                bg_soft: t(96.0, 0.0025, 286.0),
                bg_soft_2: t(93.0, 0.0035, 286.0),
                bg_soft_3: t(90.0, 0.0045, 286.0),
                bg_field: t(95.2, 0.0025, 286.0),
                bg_current: t(91.0, 0.004, 286.0),
                fg: t(21.0, 0.006, 286.0),
                fg_muted: t(46.0, 0.0104, 286.0),
                border: t(91.0, 0.0035, 286.0),
                border_strong: t(83.0, 0.0055, 286.0),
                border_field: t(56.0, 0.007, 286.0),
                ink: t(21.0, 0.006, 286.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(82.0, 0.155, 76.0),
                on_lit: t(20.0, 0.006, 286.0),
                bubble_user: t(93.5, 0.004, 286.0),
                on_bubble_user: t(20.0, 0.006, 286.0),
                accent: t(21.0, 0.006, 286.0),
            },
            Shades {
                bg: t(21.0, 0.006, 286.0),
                bg_side: t(17.0, 0.0056, 286.0),
                bg_raised: t(26.0, 0.0066, 286.0),
                bg_card: t(24.5, 0.006, 286.0),
                bg_soft: t(26.5, 0.0066, 286.0),
                bg_soft_2: t(30.5, 0.0072, 286.0),
                bg_soft_3: t(35.0, 0.0078, 286.0),
                bg_field: t(31.5, 0.0075, 286.0),
                bg_current: t(30.5, 0.0072, 286.0),
                fg: t(97.5, 0.001, 286.0),
                fg_muted: t(74.0, 0.0054, 286.0),
                border: t(30.5, 0.0066, 286.0),
                border_strong: t(40.5, 0.0072, 286.0),
                border_field: t(63.0, 0.0096, 286.0),
                ink: t(97.5, 0.001, 286.0),
                on_ink: t(20.5, 0.006, 286.0),
                lit: t(80.5, 0.15, 74.0),
                on_lit: t(20.0, 0.006, 286.0),
                bubble_user: t(33.0, 0.008, 286.0),
                on_bubble_user: t(97.0, 0.002, 286.0),
                accent: t(97.5, 0.001, 286.0),
            },
        )),
    },
    Set {
        id: "zinc-mono",
        name: "Zinc black",
        shades: Some((
            Shades {
                bg: t(100.0, 0.0, 286.0),
                bg_side: t(97.2, 0.0024, 286.0),
                bg_raised: t(100.0, 0.0, 286.0),
                bg_card: t(97.6, 0.0016, 286.0),
                bg_soft: t(96.0, 0.002, 286.0),
                bg_soft_2: t(93.0, 0.0028, 286.0),
                bg_soft_3: t(90.0, 0.0036, 286.0),
                bg_field: t(95.2, 0.002, 286.0),
                bg_current: t(91.0, 0.0032, 286.0),
                fg: t(17.0, 0.005, 286.0),
                fg_muted: t(46.0, 0.0104, 286.0),
                border: t(91.0, 0.0028, 286.0),
                border_strong: t(83.0, 0.0044, 286.0),
                border_field: t(56.0, 0.0056, 286.0),
                ink: t(17.0, 0.005, 286.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(21.0, 0.006, 286.0),
                on_lit: t(99.0, 0.0, 0.0),
                bubble_user: t(21.0, 0.006, 286.0),
                on_bubble_user: t(98.5, 0.0, 0.0),
                accent: t(17.0, 0.005, 286.0),
            },
            Shades {
                bg: t(14.5, 0.005, 286.0),
                bg_side: t(10.5, 0.0047, 286.0),
                bg_raised: t(19.5, 0.0055, 286.0),
                bg_card: t(18.0, 0.005, 286.0),
                bg_soft: t(20.0, 0.0055, 286.0),
                bg_soft_2: t(24.0, 0.006, 286.0),
                bg_soft_3: t(28.5, 0.0065, 286.0),
                bg_field: t(25.0, 0.0063, 286.0),
                bg_current: t(24.0, 0.006, 286.0),
                fg: t(97.5, 0.001, 286.0),
                fg_muted: t(72.0, 0.0054, 286.0),
                border: t(24.0, 0.0055, 286.0),
                border_strong: t(34.0, 0.006, 286.0),
                border_field: t(63.0, 0.0096, 286.0),
                ink: t(97.5, 0.001, 286.0),
                on_ink: t(14.0, 0.005, 286.0),
                lit: t(97.0, 0.001, 286.0),
                on_lit: t(16.0, 0.005, 286.0),
                bubble_user: t(27.4, 0.006, 286.0),
                on_bubble_user: t(97.5, 0.001, 286.0),
                accent: t(97.5, 0.001, 286.0),
            },
        )),
    },
    Set {
        id: "zinc-blue",
        name: "Zinc blue",
        shades: Some((
            Shades {
                bg: t(100.0, 0.0, 286.0),
                bg_side: t(96.4, 0.003, 286.0),
                bg_raised: t(100.0, 0.0, 286.0),
                bg_card: t(97.6, 0.002, 286.0),
                bg_soft: t(96.0, 0.0025, 286.0),
                bg_soft_2: t(93.0, 0.0035, 286.0),
                bg_soft_3: t(90.0, 0.0045, 286.0),
                bg_field: t(95.2, 0.0025, 286.0),
                bg_current: t(91.0, 0.004, 286.0),
                fg: t(21.0, 0.006, 286.0),
                fg_muted: t(46.0, 0.0104, 286.0),
                border: t(91.0, 0.0035, 286.0),
                border_strong: t(83.0, 0.0055, 286.0),
                border_field: t(56.0, 0.007, 286.0),
                ink: t(21.0, 0.006, 286.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(55.0, 0.2, 260.0),
                on_lit: t(99.0, 0.0, 0.0),
                bubble_user: t(55.0, 0.2, 260.0),
                on_bubble_user: t(99.0, 0.0, 0.0),
                accent: t(21.0, 0.006, 286.0),
            },
            Shades {
                bg: t(20.0, 0.006, 286.0),
                bg_side: t(16.0, 0.0056, 286.0),
                bg_raised: t(25.0, 0.0066, 286.0),
                bg_card: t(23.5, 0.006, 286.0),
                bg_soft: t(25.5, 0.0066, 286.0),
                bg_soft_2: t(29.5, 0.0072, 286.0),
                bg_soft_3: t(34.0, 0.0078, 286.0),
                bg_field: t(30.5, 0.0075, 286.0),
                bg_current: t(29.5, 0.0072, 286.0),
                fg: t(97.5, 0.001, 286.0),
                fg_muted: t(74.0, 0.0054, 286.0),
                border: t(29.5, 0.0066, 286.0),
                border_strong: t(39.5, 0.0072, 286.0),
                border_field: t(63.0, 0.0096, 286.0),
                ink: t(97.5, 0.001, 286.0),
                on_ink: t(19.5, 0.006, 286.0),
                lit: t(62.0, 0.17, 258.0),
                on_lit: t(15.0, 0.02, 260.0),
                bubble_user: t(46.0, 0.16, 261.0),
                on_bubble_user: t(99.0, 0.0, 0.0),
                accent: t(97.5, 0.001, 286.0),
            },
        )),
    },
    Set {
        id: "stone",
        name: "Stone",
        shades: Some((
            Shades {
                bg: t(99.6, 0.002, 75.0),
                bg_side: t(95.2, 0.0045, 75.0),
                bg_raised: t(100.0, 0.002, 75.0),
                bg_card: t(97.2, 0.003, 75.0),
                bg_soft: t(95.6, 0.0037, 75.0),
                bg_soft_2: t(92.6, 0.0053, 75.0),
                bg_soft_3: t(89.6, 0.0067, 75.0),
                bg_field: t(94.8, 0.0037, 75.0),
                bg_current: t(90.6, 0.006, 75.0),
                fg: t(21.6, 0.01, 60.0),
                fg_muted: t(46.0, 0.0104, 75.0),
                border: t(90.6, 0.0053, 75.0),
                border_strong: t(82.6, 0.0083, 75.0),
                border_field: t(56.0, 0.0105, 75.0),
                ink: t(21.6, 0.01, 60.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(66.0, 0.17, 46.0),
                on_lit: t(18.0, 0.02, 50.0),
                bubble_user: t(93.0, 0.012, 75.0),
                on_bubble_user: t(22.0, 0.012, 60.0),
                accent: t(21.6, 0.01, 60.0),
            },
            Shades {
                bg: t(21.0, 0.008, 60.0),
                bg_side: t(17.0, 0.0075, 60.0),
                bg_raised: t(26.0, 0.0088, 60.0),
                bg_card: t(24.5, 0.008, 60.0),
                bg_soft: t(26.5, 0.0088, 60.0),
                bg_soft_2: t(30.5, 0.0096, 60.0),
                bg_soft_3: t(35.0, 0.0104, 60.0),
                bg_field: t(31.5, 0.01, 60.0),
                bg_current: t(30.5, 0.0096, 60.0),
                fg: t(96.0, 0.008, 75.0),
                fg_muted: t(74.0, 0.0072, 60.0),
                border: t(30.5, 0.0088, 60.0),
                border_strong: t(40.5, 0.0096, 60.0),
                border_field: t(63.0, 0.0096, 60.0),
                ink: t(96.0, 0.008, 75.0),
                on_ink: t(20.5, 0.008, 60.0),
                lit: t(76.0, 0.15, 56.0),
                on_lit: t(18.0, 0.02, 50.0),
                bubble_user: t(33.0, 0.013, 60.0),
                on_bubble_user: t(96.0, 0.008, 75.0),
                accent: t(96.0, 0.008, 75.0),
            },
        )),
    },
    Set {
        id: "paper",
        name: "Paper",
        shades: Some((
            Shades {
                bg: t(98.6, 0.006, 72.0),
                bg_side: t(94.2, 0.0102, 72.0),
                bg_raised: t(99.4, 0.003, 72.0),
                bg_card: t(96.2, 0.0068, 72.0),
                bg_soft: t(94.6, 0.0085, 72.0),
                bg_soft_2: t(91.6, 0.0119, 72.0),
                bg_soft_3: t(88.6, 0.0153, 72.0),
                bg_field: t(93.8, 0.0085, 72.0),
                bg_current: t(89.6, 0.0136, 72.0),
                fg: t(24.0, 0.015, 55.0),
                fg_muted: t(46.0, 0.0221, 72.0),
                border: t(89.6, 0.0119, 72.0),
                border_strong: t(81.6, 0.0187, 72.0),
                border_field: t(56.0, 0.0238, 72.0),
                ink: t(24.0, 0.015, 55.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(56.5, 0.14, 40.0),
                on_lit: t(99.0, 0.0, 0.0),
                bubble_user: t(91.5, 0.024, 68.0),
                on_bubble_user: t(24.0, 0.02, 55.0),
                accent: t(24.0, 0.015, 55.0),
            },
            Shades {
                bg: t(23.0, 0.009, 65.0),
                bg_side: t(19.0, 0.0085, 65.0),
                bg_raised: t(28.0, 0.0099, 65.0),
                bg_card: t(26.5, 0.009, 65.0),
                bg_soft: t(28.5, 0.0099, 65.0),
                bg_soft_2: t(32.5, 0.0108, 65.0),
                bg_soft_3: t(37.0, 0.0117, 65.0),
                bg_field: t(33.5, 0.0112, 65.0),
                bg_current: t(32.5, 0.0108, 65.0),
                fg: t(94.5, 0.013, 80.0),
                fg_muted: t(74.0, 0.0081, 65.0),
                border: t(32.5, 0.0099, 65.0),
                border_strong: t(42.5, 0.0108, 65.0),
                border_field: t(63.0, 0.0108, 65.0),
                ink: t(94.5, 0.013, 80.0),
                on_ink: t(22.5, 0.009, 65.0),
                lit: t(72.0, 0.13, 44.0),
                on_lit: t(17.0, 0.02, 45.0),
                bubble_user: t(35.0, 0.016, 60.0),
                on_bubble_user: t(95.0, 0.012, 80.0),
                accent: t(94.5, 0.013, 80.0),
            },
        )),
    },
    Set {
        id: "pine",
        name: "Pine",
        shades: Some((
            Shades {
                bg: t(100.0, 0.0, 160.0),
                bg_side: t(95.6, 0.0084, 160.0),
                bg_raised: t(100.0, 0.0, 160.0),
                bg_card: t(97.6, 0.0056, 160.0),
                bg_soft: t(96.0, 0.007, 160.0),
                bg_soft_2: t(93.0, 0.0098, 160.0),
                bg_soft_3: t(90.0, 0.0126, 160.0),
                bg_field: t(95.2, 0.007, 160.0),
                bg_current: t(91.0, 0.0112, 160.0),
                fg: t(21.0, 0.015, 165.0),
                fg_muted: t(46.0, 0.0182, 160.0),
                border: t(91.0, 0.0098, 160.0),
                border_strong: t(83.0, 0.0154, 160.0),
                border_field: t(56.0, 0.0196, 160.0),
                ink: t(21.0, 0.015, 165.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(50.0, 0.11, 160.0),
                on_lit: t(99.0, 0.0, 0.0),
                bubble_user: t(92.0, 0.035, 160.0),
                on_bubble_user: t(22.0, 0.03, 165.0),
                accent: t(21.0, 0.015, 165.0),
            },
            Shades {
                bg: t(20.0, 0.014, 165.0),
                bg_side: t(16.0, 0.0132, 165.0),
                bg_raised: t(25.0, 0.0154, 165.0),
                bg_card: t(23.5, 0.014, 165.0),
                bg_soft: t(25.5, 0.0154, 165.0),
                bg_soft_2: t(29.5, 0.0168, 165.0),
                bg_soft_3: t(34.0, 0.0182, 165.0),
                bg_field: t(30.5, 0.0175, 165.0),
                bg_current: t(29.5, 0.0168, 165.0),
                fg: t(95.5, 0.008, 150.0),
                fg_muted: t(74.0, 0.0126, 165.0),
                border: t(29.5, 0.0154, 165.0),
                border_strong: t(39.5, 0.0168, 165.0),
                border_field: t(63.0, 0.0168, 165.0),
                ink: t(95.5, 0.008, 150.0),
                on_ink: t(19.5, 0.014, 165.0),
                lit: t(78.0, 0.14, 160.0),
                on_lit: t(17.0, 0.03, 165.0),
                bubble_user: t(35.0, 0.045, 165.0),
                on_bubble_user: t(96.0, 0.012, 150.0),
                accent: t(95.5, 0.008, 150.0),
            },
        )),
    },
    Set {
        id: "midnight",
        name: "Midnight",
        shades: Some((
            Shades {
                bg: t(100.0, 0.0, 262.0),
                bg_side: t(95.6, 0.0096, 262.0),
                bg_raised: t(100.0, 0.0, 262.0),
                bg_card: t(97.6, 0.0064, 262.0),
                bg_soft: t(96.0, 0.008, 262.0),
                bg_soft_2: t(93.0, 0.0112, 262.0),
                bg_soft_3: t(90.0, 0.0144, 262.0),
                bg_field: t(95.2, 0.008, 262.0),
                bg_current: t(91.0, 0.0128, 262.0),
                fg: t(20.0, 0.03, 265.0),
                fg_muted: t(46.0, 0.0208, 262.0),
                border: t(91.0, 0.0112, 262.0),
                border_strong: t(83.0, 0.0176, 262.0),
                border_field: t(56.0, 0.0224, 262.0),
                ink: t(20.0, 0.03, 265.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(54.0, 0.2, 264.0),
                on_lit: t(99.0, 0.0, 0.0),
                bubble_user: t(54.0, 0.2, 264.0),
                on_bubble_user: t(99.0, 0.0, 0.0),
                accent: t(20.0, 0.03, 265.0),
            },
            Shades {
                bg: t(19.5, 0.032, 265.0),
                bg_side: t(15.5, 0.0301, 265.0),
                bg_raised: t(24.5, 0.0352, 265.0),
                bg_card: t(23.0, 0.032, 265.0),
                bg_soft: t(25.0, 0.0352, 265.0),
                bg_soft_2: t(29.0, 0.0384, 265.0),
                bg_soft_3: t(33.5, 0.0416, 265.0),
                bg_field: t(30.0, 0.04, 265.0),
                bg_current: t(29.0, 0.0384, 265.0),
                fg: t(95.0, 0.012, 260.0),
                fg_muted: t(74.0, 0.0288, 265.0),
                border: t(29.0, 0.0352, 265.0),
                border_strong: t(39.0, 0.0384, 265.0),
                border_field: t(63.0, 0.0384, 265.0),
                ink: t(95.0, 0.012, 260.0),
                on_ink: t(19.0, 0.032, 265.0),
                lit: t(72.0, 0.14, 255.0),
                on_lit: t(16.0, 0.04, 265.0),
                bubble_user: t(42.0, 0.13, 264.0),
                on_bubble_user: t(97.0, 0.01, 260.0),
                accent: t(95.0, 0.012, 260.0),
            },
        )),
    },
    Set {
        id: "rose",
        name: "Rosewood",
        shades: Some((
            Shades {
                bg: t(100.0, 0.0, 15.0),
                bg_side: t(95.6, 0.0066, 15.0),
                bg_raised: t(100.0, 0.0, 15.0),
                bg_card: t(97.6, 0.0044, 15.0),
                bg_soft: t(96.0, 0.0055, 15.0),
                bg_soft_2: t(93.0, 0.0077, 15.0),
                bg_soft_3: t(90.0, 0.0099, 15.0),
                bg_field: t(95.2, 0.0055, 15.0),
                bg_current: t(91.0, 0.0088, 15.0),
                fg: t(21.0, 0.014, 10.0),
                fg_muted: t(46.0, 0.0143, 15.0),
                border: t(91.0, 0.0077, 15.0),
                border_strong: t(83.0, 0.0121, 15.0),
                border_field: t(56.0, 0.0154, 15.0),
                ink: t(21.0, 0.014, 10.0),
                on_ink: t(99.0, 0.0, 0.0),
                lit: t(48.0, 0.14, 345.0),
                on_lit: t(99.0, 0.0, 0.0),
                bubble_user: t(93.0, 0.025, 12.0),
                on_bubble_user: t(24.0, 0.04, 10.0),
                accent: t(21.0, 0.014, 10.0),
            },
            Shades {
                bg: t(20.5, 0.014, 12.0),
                bg_side: t(16.5, 0.0132, 12.0),
                bg_raised: t(25.5, 0.0154, 12.0),
                bg_card: t(24.0, 0.014, 12.0),
                bg_soft: t(26.0, 0.0154, 12.0),
                bg_soft_2: t(30.0, 0.0168, 12.0),
                bg_soft_3: t(34.5, 0.0182, 12.0),
                bg_field: t(31.0, 0.0175, 12.0),
                bg_current: t(30.0, 0.0168, 12.0),
                fg: t(95.5, 0.009, 25.0),
                fg_muted: t(74.0, 0.0126, 12.0),
                border: t(30.0, 0.0154, 12.0),
                border_strong: t(40.0, 0.0168, 12.0),
                border_field: t(63.0, 0.0168, 12.0),
                ink: t(95.5, 0.009, 25.0),
                on_ink: t(20.0, 0.014, 12.0),
                lit: t(77.0, 0.11, 345.0),
                on_lit: t(17.0, 0.03, 10.0),
                bubble_user: t(36.0, 0.045, 10.0),
                on_bubble_user: t(96.0, 0.01, 20.0),
                accent: t(95.5, 0.009, 25.0),
            },
        )),
    },
    Set {
        id: "slate",
        name: "Slate",
        shades: None,
    },
];

/// The first of [`ALL`] until the person chooses another.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);

/// The place in [`ALL`] of the set every window of the program is drawn in.
pub fn chosen() -> usize {
    CHOSEN.load(Ordering::Relaxed)
}

/// Draws in the set `id` from now on; false when there is none of that name.
pub fn choose(id: &str) -> bool {
    let at = ALL.iter().position(|set| set.id == id);
    if let Some(at) = at {
        CHOSEN.store(at, Ordering::Relaxed);
    }
    at.is_some()
}

impl Set {
    /// Puts the colours of this set over those of `k`.
    pub fn paint(&self, k: &mut Tokens) {
        let Some((light, dark)) = &self.shades else {
            return;
        };
        let s = match k.scheme {
            Scheme::Light => light,
            Scheme::Dark => dark,
        };
        k.bg = s.bg.color();
        k.bg_side = s.bg_side.color();
        k.bg_raised = s.bg_raised.color();
        k.bg_card = s.bg_card.color();
        k.bg_soft = s.bg_soft.color();
        k.bg_soft_2 = s.bg_soft_2.color();
        k.bg_soft_3 = s.bg_soft_3.color();
        k.bg_field = s.bg_field.color();
        k.bg_current = s.bg_current.color();
        k.fg = s.fg.color();
        k.fg_muted = s.fg_muted.color();
        k.border = s.border.color();
        k.border_strong = s.border_strong.color();
        k.border_field = s.border_field.color();
        k.ink = s.ink.color();
        k.on_ink = s.on_ink.color();
        k.lit = s.lit.color();
        k.on_lit = s.on_lit.color();
        k.bubble_user = s.bubble_user.color();
        k.on_bubble_user = s.on_bubble_user.color();
        k.accent = s.accent.color();
        let hover = if k.scheme.is_dark() { 0.06 } else { 0.05 };
        k.bg_hover = s.fg.alpha(hover).color();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weft::ColorExt;

    /// Words are read on whatever they lie on, in every set, by day and by night.
    #[test]
    fn words_are_read_in_every_set() {
        for set in &ALL {
            for scheme in [Scheme::Light, Scheme::Dark] {
                let k = Tokens::painted(scheme, set);
                for (over, under) in [
                    (k.fg, k.bg),
                    (k.fg, k.bg_soft_3),
                    (k.fg_muted, k.bg),
                    (k.fg_muted, k.bg_side),
                    (k.fg_muted, k.bg_soft_2),
                    (k.fg_muted, k.bg_raised),
                    (k.fg_muted, k.bg_field),
                    (k.fg_muted, k.bg_current),
                    (k.on_ink, k.ink),
                    (k.on_lit, k.lit),
                    (k.on_bubble_user, k.bubble_user),
                    (k.danger, k.bg_soft),
                    (k.danger, k.bg_raised),
                    (k.danger, k.bg_card),
                    (k.on_danger, k.danger),
                    (k.warn, k.bg_side),
                    (k.warn, k.bg_current),
                    (k.warn, k.bg_card),
                    (k.warn, k.warn_soft),
                    (k.fg, k.diff_add),
                    (k.fg, k.diff_del),
                ] {
                    let got = over.contrast(under);
                    assert!(got >= 4.5, "{} {scheme:?}: {got}", set.id);
                }
                // A checkbox is told from what it is on by its edge alone.
                for under in [k.bg, k.bg_side, k.bg_card, k.bg_raised] {
                    let got = k.border_field.contrast(under);
                    assert!(got >= 3.0, "{} {scheme:?}, an edge: {got}", set.id);
                }
            }
        }
    }

    /// Words are read over glass too, in every set, with the worst behind the window: white by
    /// night, black by day.
    #[test]
    fn words_are_read_over_glass_in_every_set() {
        // `tone` as it is drawn over `under`: the system mixes the two as they are written.
        fn over(tone: weft::Color, under: weft::Color) -> weft::Color {
            let mix = |a: f32, b: f32| a * tone.a + b * (1.0 - tone.a);
            weft::Color {
                r: mix(tone.r, under.r),
                g: mix(tone.g, under.g),
                b: mix(tone.b, under.b),
                a: 1.0,
            }
        }
        for set in &ALL {
            for scheme in [Scheme::Light, Scheme::Dark] {
                let k = crate::glass::Glass::Window.tint(&Tokens::painted(scheme, set));
                // What the system's material was measured to be there, on macOS 27.
                let glass = if scheme.is_dark() { 84 } else { 204 };
                let glass = weft::Color::rgba8(glass, glass, glass, 255);
                let (page, side) = (over(k.bg, glass), over(k.bg_side, glass));
                for (what, word, under, least) in [
                    ("a word on the page", k.fg, page, 4.5),
                    ("a quiet word on the page", k.fg_muted, page, 4.5),
                    ("a word in the sidebar", k.fg, side, 4.5),
                    ("a quiet word in the sidebar", k.fg_muted, side, 4.5),
                    (
                        "a quiet word pointed at",
                        k.fg_muted,
                        over(k.bg_hover, side),
                        4.5,
                    ),
                    ("a warning in the sidebar", k.warn, side, 4.5),
                    ("an edge on the page", k.border_field, page, 3.0),
                    ("an edge beside the page", k.border_field, side, 3.0),
                ] {
                    let got = word.contrast(under);
                    assert!(got >= least, "{} {scheme:?}, {what}: {got}", set.id);
                }
            }
        }
    }

    /// Red is what cannot be undone: the main button of a set keeps away from it.
    #[test]
    fn no_main_button_is_red() {
        for set in &ALL {
            let Some((light, dark)) = set.shades else {
                continue;
            };
            for (lit, danger) in [
                (light.lit, crate::tokens::DANGER.light),
                (dark.lit, crate::tokens::DANGER.dark),
            ] {
                let apart = ((lit.h - danger.h + 540.0).rem_euclid(360.0) - 180.0).abs();
                assert!(lit.c < 0.05 || apart > 12.0, "{}: {apart}", set.id);
            }
        }
    }
}
