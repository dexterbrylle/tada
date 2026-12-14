//! The liquid colours and alphas, as plain sRGB so no drawing code needs AppKit.
use crate::model::{Disclosure, Vendor};

/// A colour in sRGB, 8 bits per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// What a fill is for. Only Antigravity draws its pools differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meter<'a> {
    Gauge,
    Pool(Option<&'a str>),
}

pub const BAR_ALPHA: f64 = 0.92;
pub const ORB_ALPHA: f64 = 0.95;
pub const FAILED_ALPHA: f64 = 0.46;
pub const UNHOVERED_ALPHA: f64 = 0.70;

const CLAUDE_DARK: Rgb = Rgb(0xE8, 0x7D, 0x5A);
const CLAUDE_LIGHT: Rgb = Rgb(0xD4, 0x66, 0x43);
const CODEX_DARK: Rgb = Rgb(0x34, 0xC7, 0x8A);
const CODEX_LIGHT: Rgb = Rgb(0x1F, 0xA9, 0x71);
const DEEPSEEK_DARK: Rgb = Rgb(0x4D, 0x89, 0xFF);
const DEEPSEEK_LIGHT: Rgb = Rgb(0x34, 0x6E, 0xEB);
const ANTIGRAVITY_DARK: Rgb = Rgb(0x7A, 0x7E, 0xFF);
const ANTIGRAVITY_LIGHT: Rgb = Rgb(0x63, 0x66, 0xF1);
const OPENCODE_DARK: Rgb = Rgb(0xF2, 0xB8, 0x4B);
const OPENCODE_LIGHT: Rgb = Rgb(0xC9, 0x8A, 0x1A);
const OMP_DARK: Rgb = Rgb(0x38, 0xC8, 0xD4);
const OMP_LIGHT: Rgb = Rgb(0x16, 0x9A, 0xA6);
const KIMI_DARK: Rgb = Rgb(0xC0, 0x7B, 0xFF);
const KIMI_LIGHT: Rgb = Rgb(0x9A, 0x52, 0xE8);
const MOONSHOT_DARK: Rgb = Rgb(0xE6, 0x6B, 0xA8);
const MOONSHOT_LIGHT: Rgb = Rgb(0xCC, 0x4B, 0x8C);

fn solid(vendor: Vendor, dark: bool) -> Rgb {
    match (vendor, dark) {
        (Vendor::Claude, true) => CLAUDE_DARK,
        (Vendor::Claude, false) => CLAUDE_LIGHT,
        (Vendor::Codex, true) => CODEX_DARK,
        (Vendor::Codex, false) => CODEX_LIGHT,
        (Vendor::DeepSeek, true) => DEEPSEEK_DARK,
        (Vendor::DeepSeek, false) => DEEPSEEK_LIGHT,
        (Vendor::Antigravity, true) => ANTIGRAVITY_DARK,
        (Vendor::Antigravity, false) => ANTIGRAVITY_LIGHT,
        (Vendor::OpenCode, true) => OPENCODE_DARK,
        (Vendor::OpenCode, false) => OPENCODE_LIGHT,
        (Vendor::Omp, true) => OMP_DARK,
        (Vendor::Omp, false) => OMP_LIGHT,
        (Vendor::Kimi, true) => KIMI_DARK,
        (Vendor::Kimi, false) => KIMI_LIGHT,
        (Vendor::Moonshot, true) => MOONSHOT_DARK,
        (Vendor::Moonshot, false) => MOONSHOT_LIGHT,
    }
}

/// The healthy fill. One stop at 0.0 is a solid colour; Antigravity's gradient
/// stops are ascending from 0.0 to 1.0.
pub fn fill_stops(vendor: Vendor, meter: Meter, dark: bool) -> Vec<(f64, Rgb)> {
    match vendor {
        Vendor::Antigravity => antigravity_stops(meter, dark),
        _ => vec![(0.0, solid(vendor, dark))],
    }
}

fn antigravity_stops(meter: Meter, dark: bool) -> Vec<(f64, Rgb)> {
    match meter {
        Meter::Gauge | Meter::Pool(None) => {
            if dark {
                vec![
                    (0.0, Rgb(0x4F, 0x8C, 0xFF)),
                    (0.52, Rgb(0x8E, 0x75, 0xFF)),
                    (1.0, Rgb(0xD9, 0x65, 0x70)),
                ]
            } else {
                vec![
                    (0.0, Rgb(0x3B, 0x78, 0xE7)),
                    (0.52, Rgb(0x7B, 0x61, 0xFF)),
                    (1.0, Rgb(0xC8, 0x52, 0x60)),
                ]
            }
        }
        Meter::Pool(Some("Gemini")) => {
            if dark {
                vec![(0.0, Rgb(0x4F, 0x8C, 0xFF)), (1.0, Rgb(0x8E, 0x75, 0xFF))]
            } else {
                vec![(0.0, Rgb(0x3B, 0x78, 0xE7)), (1.0, Rgb(0x7B, 0x61, 0xFF))]
            }
        }
        Meter::Pool(Some(_)) => {
            if dark {
                vec![(0.0, Rgb(0x8E, 0x75, 0xFF)), (1.0, CLAUDE_DARK)]
            } else {
                vec![(0.0, Rgb(0x7B, 0x61, 0xFF)), (1.0, CLAUDE_LIGHT)]
            }
        }
    }
}

/// Hover and active capsule tint.
pub fn accent(vendor: Vendor, dark: bool) -> Rgb {
    solid(vendor, dark)
}

/// `(fill, border)` alpha for a hover or active capsule.
pub fn capsule_alpha(dark: bool, boosted: bool) -> (f64, f64) {
    match (dark, boosted) {
        (true, false) => (0.08, 0.16),
        (false, false) => (0.06, 0.14),
        (true, true) => (0.11, 0.24),
        (false, true) => (0.09, 0.24),
    }
}

/// Gauge graphic alpha: the focus stays at full strength, the rest dim.
pub fn gauge_alpha(vendor: Vendor, hovered: Option<Vendor>, disclosure: Disclosure) -> f64 {
    let focus = hovered.or(match disclosure {
        Disclosure::Single(open) => Some(open),
        Disclosure::Collapsed | Disclosure::All => None,
    });
    match focus {
        Some(focus) if focus != vendor => UNHOVERED_ALPHA,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_vendors_are_one_solid_stop() {
        for dark in [false, true] {
            assert_eq!(
                fill_stops(Vendor::Claude, Meter::Gauge, dark),
                vec![(0.0, accent(Vendor::Claude, dark))]
            );
            assert_eq!(
                fill_stops(Vendor::Codex, Meter::Pool(Some("Gemini")), dark),
                vec![(0.0, accent(Vendor::Codex, dark))]
            );
            assert_eq!(
                fill_stops(Vendor::DeepSeek, Meter::Pool(None), dark),
                vec![(0.0, accent(Vendor::DeepSeek, dark))]
            );
        }
        assert_eq!(accent(Vendor::Claude, true), Rgb(0xE8, 0x7D, 0x5A));
        assert_eq!(accent(Vendor::Claude, false), Rgb(0xD4, 0x66, 0x43));
        assert_eq!(accent(Vendor::Codex, true), Rgb(0x34, 0xC7, 0x8A));
        assert_eq!(accent(Vendor::Codex, false), Rgb(0x1F, 0xA9, 0x71));
        assert_eq!(accent(Vendor::DeepSeek, true), Rgb(0x4D, 0x89, 0xFF));
        assert_eq!(accent(Vendor::DeepSeek, false), Rgb(0x34, 0x6E, 0xEB));
    }

    #[test]
    fn antigravity_accent_is_the_iris_midpoint() {
        assert_eq!(accent(Vendor::Antigravity, true), Rgb(0x7A, 0x7E, 0xFF));
        assert_eq!(accent(Vendor::Antigravity, false), Rgb(0x63, 0x66, 0xF1));
    }

    #[test]
    fn the_new_vendors_have_one_solid_stop_each() {
        for vendor in [
            Vendor::OpenCode,
            Vendor::Omp,
            Vendor::Kimi,
            Vendor::Moonshot,
        ] {
            for dark in [false, true] {
                assert_eq!(
                    fill_stops(vendor, Meter::Gauge, dark),
                    vec![(0.0, accent(vendor, dark))]
                );
            }
        }
        assert_eq!(accent(Vendor::OpenCode, true), Rgb(0xF2, 0xB8, 0x4B));
        assert_eq!(accent(Vendor::OpenCode, false), Rgb(0xC9, 0x8A, 0x1A));
        assert_eq!(accent(Vendor::Omp, true), Rgb(0x38, 0xC8, 0xD4));
        assert_eq!(accent(Vendor::Omp, false), Rgb(0x16, 0x9A, 0xA6));
        assert_eq!(accent(Vendor::Kimi, true), Rgb(0xC0, 0x7B, 0xFF));
        assert_eq!(accent(Vendor::Kimi, false), Rgb(0x9A, 0x52, 0xE8));
        assert_eq!(accent(Vendor::Moonshot, true), Rgb(0xE6, 0x6B, 0xA8));
        assert_eq!(accent(Vendor::Moonshot, false), Rgb(0xCC, 0x4B, 0x8C));
    }

    #[test]
    fn antigravity_gauge_and_unnamed_pool_are_the_three_stop_gradient() {
        let dark = fill_stops(Vendor::Antigravity, Meter::Gauge, true);
        assert_eq!(
            dark,
            vec![
                (0.0, Rgb(0x4F, 0x8C, 0xFF)),
                (0.52, Rgb(0x8E, 0x75, 0xFF)),
                (1.0, Rgb(0xD9, 0x65, 0x70)),
            ]
        );
        assert_eq!(
            fill_stops(Vendor::Antigravity, Meter::Pool(None), true),
            dark
        );
        let light = fill_stops(Vendor::Antigravity, Meter::Pool(None), false);
        assert_eq!(
            light,
            vec![
                (0.0, Rgb(0x3B, 0x78, 0xE7)),
                (0.52, Rgb(0x7B, 0x61, 0xFF)),
                (1.0, Rgb(0xC8, 0x52, 0x60)),
            ]
        );
        assert_eq!(fill_stops(Vendor::Antigravity, Meter::Gauge, false), light);
    }

    #[test]
    fn antigravity_pools_use_their_two_stop_pair() {
        let gemini_dark = fill_stops(Vendor::Antigravity, Meter::Pool(Some("Gemini")), true);
        assert_eq!(
            gemini_dark,
            vec![(0.0, Rgb(0x4F, 0x8C, 0xFF)), (1.0, Rgb(0x8E, 0x75, 0xFF))]
        );
        assert_eq!(
            fill_stops(Vendor::Antigravity, Meter::Pool(Some("Gemini")), false),
            vec![(0.0, Rgb(0x3B, 0x78, 0xE7)), (1.0, Rgb(0x7B, 0x61, 0xFF))]
        );

        let other_dark = fill_stops(
            Vendor::Antigravity,
            Meter::Pool(Some("Claude and GPT")),
            true,
        );
        assert_eq!(
            other_dark,
            vec![(0.0, Rgb(0x8E, 0x75, 0xFF)), (1.0, CLAUDE_DARK)]
        );
        assert_eq!(
            fill_stops(
                Vendor::Antigravity,
                Meter::Pool(Some("Claude and GPT")),
                false
            ),
            vec![(0.0, Rgb(0x7B, 0x61, 0xFF)), (1.0, CLAUDE_LIGHT)]
        );
    }

    #[test]
    fn every_gradient_ascends_from_zero_to_one() {
        for vendor in Vendor::ALL {
            for meter in [
                Meter::Gauge,
                Meter::Pool(None),
                Meter::Pool(Some("Gemini")),
                Meter::Pool(Some("Other")),
            ] {
                for dark in [false, true] {
                    let stops = fill_stops(vendor, meter, dark);
                    assert!(!stops.is_empty(), "{vendor:?} {meter:?} {dark}");
                    assert_eq!(stops[0].0, 0.0, "{vendor:?} {meter:?} {dark}");
                    if stops.len() > 1 {
                        assert_eq!(stops.last().unwrap().0, 1.0, "{vendor:?} {meter:?} {dark}");
                    }
                    for pair in stops.windows(2) {
                        assert!(pair[0].0 < pair[1].0, "{vendor:?} {meter:?} {dark}");
                    }
                }
            }
        }
    }

    #[test]
    fn alphas_are_the_documented_values() {
        assert_eq!(BAR_ALPHA, 0.92);
        assert_eq!(ORB_ALPHA, 0.95);
        assert_eq!(FAILED_ALPHA, 0.46);
        assert_eq!(UNHOVERED_ALPHA, 0.70);

        assert_eq!(capsule_alpha(true, false), (0.08, 0.16));
        assert_eq!(capsule_alpha(false, false), (0.06, 0.14));
        assert_eq!(capsule_alpha(true, true), (0.11, 0.24));
        assert_eq!(capsule_alpha(false, true), (0.09, 0.24));
    }

    #[test]
    fn gauge_alpha_follows_hover_then_selection() {
        assert_eq!(
            gauge_alpha(Vendor::Claude, None, Disclosure::Collapsed),
            1.0
        );
        assert_eq!(gauge_alpha(Vendor::Claude, None, Disclosure::All), 1.0);
        assert_eq!(
            gauge_alpha(Vendor::Claude, Some(Vendor::Claude), Disclosure::Collapsed),
            1.0
        );
        assert_eq!(
            gauge_alpha(Vendor::Codex, Some(Vendor::Claude), Disclosure::Collapsed),
            UNHOVERED_ALPHA
        );
        // Nothing hovered: the open vendor keeps the focus.
        assert_eq!(
            gauge_alpha(Vendor::Claude, None, Disclosure::Single(Vendor::Claude)),
            1.0
        );
        assert_eq!(
            gauge_alpha(Vendor::Codex, None, Disclosure::Single(Vendor::Claude)),
            UNHOVERED_ALPHA
        );
        // Hover wins over the open vendor.
        assert_eq!(
            gauge_alpha(
                Vendor::Claude,
                Some(Vendor::Codex),
                Disclosure::Single(Vendor::Claude)
            ),
            UNHOVERED_ALPHA
        );
        assert_eq!(
            gauge_alpha(
                Vendor::Codex,
                Some(Vendor::Codex),
                Disclosure::Single(Vendor::Claude)
            ),
            1.0
        );
    }
}
