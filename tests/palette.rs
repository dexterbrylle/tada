use ai_quota::model::{Disclosure, Vendor};
use ai_quota::palette::*;

const DARK_AND_LIGHT: [bool; 2] = [true, false];
const METERS: [Meter; 4] = [
    Meter::Gauge,
    Meter::Pool(None),
    Meter::Pool(Some("Gemini")),
    Meter::Pool(Some("Claude and GPT")),
];

fn hex(v: u32) -> Rgb {
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn pick(dark: bool, if_dark: u32, if_light: u32) -> Rgb {
    hex(if dark { if_dark } else { if_light })
}

#[test]
fn plain_vendors_have_one_solid_stop_for_every_meter() {
    for dark in DARK_AND_LIGHT {
        for (vendor, colour) in [
            (Vendor::Claude, pick(dark, 0xE87D5A, 0xD46643)),
            (Vendor::Codex, pick(dark, 0x34C78A, 0x1FA971)),
            (Vendor::DeepSeek, pick(dark, 0x4D89FF, 0x346EEB)),
        ] {
            for meter in METERS {
                assert_eq!(
                    fill_stops(vendor, meter, dark),
                    [(0.0, colour)],
                    "{vendor:?} {meter:?} dark={dark}"
                );
            }
        }
    }
}

#[test]
fn antigravity_gauge_and_unnamed_pool_have_three_stops() {
    for dark in DARK_AND_LIGHT {
        let want = [
            (0.0, pick(dark, 0x4F8CFF, 0x3B78E7)),
            (0.52, pick(dark, 0x8E75FF, 0x7B61FF)),
            (1.0, pick(dark, 0xD96570, 0xC85260)),
        ];
        for meter in [Meter::Gauge, Meter::Pool(None)] {
            assert_eq!(fill_stops(Vendor::Antigravity, meter, dark), want);
        }
    }
}

#[test]
fn antigravity_named_pools_have_their_pair() {
    for dark in DARK_AND_LIGHT {
        let iris = pick(dark, 0x8E75FF, 0x7B61FF);
        assert_eq!(
            fill_stops(Vendor::Antigravity, Meter::Pool(Some("Gemini")), dark),
            [(0.0, pick(dark, 0x4F8CFF, 0x3B78E7)), (1.0, iris)]
        );
        for name in ["Claude and GPT", "Something else"] {
            assert_eq!(
                fill_stops(Vendor::Antigravity, Meter::Pool(Some(name)), dark),
                [(0.0, iris), (1.0, pick(dark, 0xE87D5A, 0xD46643))],
                "{name} dark={dark}"
            );
        }
    }
}

#[test]
fn capsule_accents() {
    for dark in DARK_AND_LIGHT {
        for (vendor, colour) in [
            (Vendor::Claude, pick(dark, 0xE87D5A, 0xD46643)),
            (Vendor::Codex, pick(dark, 0x34C78A, 0x1FA971)),
            (Vendor::Antigravity, pick(dark, 0x7A7EFF, 0x6366F1)),
            (Vendor::DeepSeek, pick(dark, 0x4D89FF, 0x346EEB)),
        ] {
            assert_eq!(accent(vendor, dark), colour, "{vendor:?} dark={dark}");
        }
    }
}

#[test]
fn alphas() {
    assert_eq!(BAR_ALPHA, 0.92);
    assert_eq!(ORB_ALPHA, 0.95);
    assert_eq!(FAILED_ALPHA, 0.46);
    assert_eq!(UNHOVERED_ALPHA, 0.70);
    assert_eq!(capsule_alpha(true, false), (0.08, 0.16));
    assert_eq!(capsule_alpha(false, false), (0.06, 0.14));
    assert_eq!(capsule_alpha(true, true), (0.11, 0.24));
    assert_eq!(capsule_alpha(false, true), (0.09, 0.24));
    for dark in DARK_AND_LIGHT {
        for boosted in [false, true] {
            assert!(capsule_alpha(dark, boosted).0 <= 0.12);
        }
    }
}

#[test]
fn gauge_alpha_for_every_hover_and_disclosure() {
    let hovers = std::iter::once(None).chain(Vendor::ALL.map(Some));
    for hovered in hovers {
        let disclosures = [Disclosure::Collapsed, Disclosure::All]
            .into_iter()
            .chain(Vendor::ALL.map(Disclosure::Single));
        for disclosure in disclosures {
            let focus = match (hovered, disclosure) {
                (Some(v), _) => Some(v),
                (None, Disclosure::Single(v)) => Some(v),
                _ => None,
            };
            for vendor in Vendor::ALL {
                let want = if focus.is_none() || focus == Some(vendor) {
                    1.0
                } else {
                    0.70
                };
                assert_eq!(
                    gauge_alpha(vendor, hovered, disclosure),
                    want,
                    "{vendor:?} hovered={hovered:?} {disclosure:?}"
                );
            }
        }
    }
}
