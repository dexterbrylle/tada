mod common;

use ai_quota::model::*;
use ai_quota::timefmt::gauge_caption;
use common::*;

const NOW: i64 = 1_797_170_400;

/// 12-hour clock text of the local time at `t`, from the local 24-hour clock.
fn clock12(t: i64) -> String {
    let l = local(t);
    let (h, m) = l.hhmm.split_once(':').unwrap();
    let h: u32 = h.parse().unwrap();
    format!(
        "{}:{m}{}",
        (h + 11) % 12 + 1,
        if h < 12 { "am" } else { "pm" }
    )
}

fn disclosures() -> impl Iterator<Item = Disclosure> {
    [Disclosure::Collapsed, Disclosure::All]
        .into_iter()
        .chain(Vendor::ALL.map(Disclosure::Single))
}

fn failing(vendor: Vendor, error: ProbeError) -> Row {
    let mut r = row(vendor, percent(50), NOW);
    r.error = Some(error);
    r
}

#[test]
fn starts_collapsed() {
    assert_eq!(Disclosure::default(), Disclosure::Collapsed);
}

#[test]
fn toggle_vendor_from_every_state() {
    for state in disclosures() {
        for vendor in Vendor::ALL {
            let want = if state == Disclosure::Single(vendor) {
                Disclosure::Collapsed
            } else {
                Disclosure::Single(vendor)
            };
            assert_eq!(state.toggle_vendor(vendor), want, "{state:?} {vendor:?}");
        }
    }
}

#[test]
fn toggle_all_from_every_state() {
    for state in disclosures() {
        let want = if state == Disclosure::All {
            Disclosure::Collapsed
        } else {
            Disclosure::All
        };
        assert_eq!(state.toggle_all(), want, "{state:?}");
    }
}

/// Every way a row can be, checked in every state. Errors and no-plan-limits
/// rows are always listed; the others only when opened.
#[test]
fn detail_vendors_for_every_kind_of_row() {
    type RowKind = (&'static str, fn(Vendor) -> Row, bool);
    let kinds: [RowKind; 7] = [
        ("healthy", |v| row(v, percent(50), NOW), false),
        ("unread", unread, false),
        (
            "failed",
            |v| failing(v, ProbeError::Failed("x".into())),
            true,
        ),
        (
            "notice",
            |v| failing(v, ProbeError::Notice("x".into())),
            true,
        ),
        (
            "not free",
            |v| failing(v, ProbeError::NotFree("x".into())),
            true,
        ),
        (
            "failed, never read",
            |v| Row {
                error: Some(ProbeError::Failed("x".into())),
                ..unread(v)
            },
            true,
        ),
        ("no plan limits", |v| row(v, Quota::NoPlanLimits, NOW), true),
    ];
    for (kind, make, always) in kinds {
        for vendor in Vendor::ALL {
            let rows = [make(vendor)];
            for state in disclosures() {
                let listed =
                    always || state == Disclosure::All || state == Disclosure::Single(vendor);
                let want: &[Vendor] = if listed { &[vendor] } else { &[] };
                assert_eq!(
                    detail_vendors(&rows, state),
                    want,
                    "{kind} {vendor:?} {state:?}"
                );
            }
        }
    }
}

#[test]
fn detail_vendors_keeps_row_order_and_ignores_absent_vendors() {
    // Deliberately not the usual vendor order.
    let rows = [
        row(Vendor::DeepSeek, balance(301, true), NOW),
        failing(Vendor::Codex, ProbeError::Failed("x".into())),
        row(Vendor::Claude, percent(90), NOW),
    ];
    use Vendor::*;
    let of = |state| detail_vendors(&rows, state);
    assert_eq!(of(Disclosure::Collapsed), [Codex]);
    assert_eq!(of(Disclosure::All), [DeepSeek, Codex, Claude]);
    assert_eq!(of(Disclosure::Single(DeepSeek)), [DeepSeek, Codex]);
    assert_eq!(of(Disclosure::Single(Claude)), [Codex, Claude]);
    assert_eq!(of(Disclosure::Single(Codex)), [Codex]);
    assert_eq!(of(Disclosure::Single(Antigravity)), [Codex]);
    for state in disclosures() {
        assert!(detail_vendors(&[], state).is_empty(), "{state:?}");
    }
}

fn five(pct: u8, resets: Reset) -> Window {
    window(Label::FiveHour, pct, resets, true)
}

fn week(pct: u8, resets: Reset) -> Window {
    window(Label::Week, pct, resets, true)
}

#[track_caller]
fn assert_limit(quota: &Quota, want: &Window) {
    assert_eq!(limiting_window(quota), Some(want));
}

#[test]
fn limiting_window_is_the_five_hour_window_not_the_lowest() {
    let want = five(80, Reset::At(NOW + 900));
    let q = pools(vec![pool(vec![week(3, Reset::At(NOW + 1)), want.clone()])]);
    assert_limit(&q, &want);
}

#[test]
fn limiting_window_takes_the_highest_five_hour_value() {
    let want = five(70, Reset::At(NOW + 900));
    let q = pools(vec![
        pool(vec![five(20, Reset::At(NOW + 1))]),
        pool(vec![want.clone()]),
    ]);
    assert_limit(&q, &want);
}

#[test]
fn limiting_window_ties() {
    let early = five(50, Reset::At(NOW + 100));
    let late = five(50, Reset::At(NOW + 200));
    for pair in [[&early, &late], [&late, &early]] {
        let q = pools(pair.map(|w| pool(vec![w.clone()])).to_vec());
        assert_limit(&q, &early);
    }
    for without in [Reset::Unknown, Reset::Text("soon".into())] {
        let q = pools(vec![
            pool(vec![five(50, without)]),
            pool(vec![late.clone()]),
        ]);
        assert_limit(&q, &late);
    }
    let first = five(50, Reset::Text("first".into()));
    let q = pools(vec![
        pool(vec![first.clone()]),
        pool(vec![five(50, Reset::Unknown)]),
    ]);
    assert_limit(&q, &first);
}

#[test]
fn limiting_window_of_a_weekly_only_vendor() {
    // The pool's value is its lowest window; the vendor's is the best pool's.
    let want = week(40, Reset::At(NOW + 500));
    let q = pools(vec![
        pool(vec![week(12, Reset::At(NOW + 1))]),
        pool(vec![week(90, Reset::At(NOW + 2)), want.clone()]),
    ]);
    assert_eq!(vendor_value(&q), Some(40));
    assert_limit(&q, &want);
}

/// A pool whose value is not the vendor's takes no part, even if one of its
/// windows shows the same number and resets sooner.
#[test]
fn limiting_window_ignores_pools_with_another_value() {
    let want = week(40, Reset::At(NOW + 500));
    let q = pools(vec![
        pool(vec![
            week(40, Reset::At(NOW + 1)),
            week(10, Reset::At(NOW + 2)),
        ]),
        pool(vec![want.clone()]),
    ]);
    assert_limit(&q, &want);
}

fn two_antigravity_pools(gemini: Vec<Window>, other: Vec<Window>) -> Quota {
    let named = |name: &str, windows| Pool {
        name: Some(name.into()),
        windows,
    };
    pools(vec![
        named("Gemini", gemini),
        named("Claude and GPT", other),
    ])
}

#[test]
fn limiting_window_with_two_antigravity_pools() {
    let want = five(64, Reset::At(NOW + 900));
    let q = two_antigravity_pools(
        vec![want.clone(), week(87, Reset::At(NOW + 1))],
        vec![week(95, Reset::At(NOW + 2))],
    );
    assert_limit(&q, &want);
}

#[test]
fn limiting_window_skips_windows_outside_the_icon() {
    let shown = week(60, Reset::At(NOW + 90));
    let hidden = |label, pct| window(label, pct, Reset::At(NOW + 1), false);
    let q = pools(vec![pool(vec![
        hidden(Label::FiveHour, 100),
        hidden(Label::Week, 60),
        hidden(Label::Week, 5),
        shown.clone(),
    ])]);
    assert_limit(&q, &shown);
    let none = pools(vec![pool(vec![hidden(Label::FiveHour, 50)])]);
    assert_eq!(limiting_window(&none), None);
}

#[test]
fn balance_and_no_plan_limits_have_no_limiting_window() {
    assert_eq!(limiting_window(&balance(301, true)), None);
    assert_eq!(limiting_window(&balance(1, false)), None);
    assert_eq!(limiting_window(&Quota::NoPlanLimits), None);
}

fn caption(quota: Quota) -> String {
    gauge_caption(&row(Vendor::Claude, quota, NOW), NOW)
}

fn one(w: Window) -> Quota {
    pools(vec![pool(vec![w])])
}

#[test]
fn caption_read_failed_wins_over_everything() {
    for error in [
        ProbeError::Failed("x".into()),
        ProbeError::Notice("x".into()),
        ProbeError::NotFree("x".into()),
    ] {
        for last_good in [
            None,
            Some(one(five(50, Reset::At(NOW + 60)))),
            Some(balance(301, true)),
            Some(Quota::NoPlanLimits),
        ] {
            let mut r = unread(Vendor::Claude);
            r.last_good = last_good.map(|quota| Reading {
                quota,
                read_at: at(NOW),
            });
            r.error = Some(error.clone());
            assert_eq!(gauge_caption(&r, NOW), "Read failed", "{r:?}");
        }
    }
}

#[test]
fn caption_by_quota_kind() {
    assert_eq!(caption(balance(301, true)), "Prepaid");
    assert_eq!(caption(balance(5, false)), "Prepaid");
    assert_eq!(caption(Quota::NoPlanLimits), "");
    assert_eq!(gauge_caption(&unread(Vendor::Codex), NOW), "");
    assert_eq!(caption(one(five(50, Reset::Unknown))), "");
}

#[test]
fn caption_is_the_reset_of_the_limiting_window() {
    // All under a day away: the exact local clock time.
    assert_eq!(
        caption(one(five(50, Reset::At(NOW + 2 * 3600 + 51 * 60)))),
        clock12(NOW + 2 * 3600 + 51 * 60)
    );
    assert_eq!(
        caption(one(five(50, Reset::At(NOW + 7 * 60)))),
        clock12(NOW + 7 * 60)
    );
    assert_eq!(caption(one(five(0, Reset::At(NOW - 5)))), "now");
    assert_eq!(
        caption(one(five(50, Reset::Text("Tuesday".into())))),
        "Tuesday"
    );

    let q = pools(vec![
        pool(vec![
            five(90, Reset::At(NOW + 3 * 3600)),
            week(2, Reset::At(NOW + 60)),
        ]),
        pool(vec![five(90, Reset::At(NOW + 3600))]),
    ]);
    assert_eq!(caption(q), clock12(NOW + 3600));
}
