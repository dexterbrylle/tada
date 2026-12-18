//! The multi-row gauge strip, its hover across rows, its dividers and the
//! capped-credit and extra-credit rows.
mod common;

use ai_quota::icon;
use ai_quota::menu::{self, gauge_fill_height, gauge_grid, Part, Preview};
use ai_quota::model::*;
use common::shot::*;
use common::*;
use objc2_foundation::{NSRect, NSSize};

/// The strip height and the cell of every vendor, from the contract alone.
fn cells(n: usize) -> (f64, Vec<(f64, f64, f64, f64)>) {
    if n <= 4 {
        let mut out = Vec::new();
        for i in 0..n {
            let width = 312.0 / n as f64;
            out.push((12.0 + i as f64 * width, 0.0, width, 116.0));
        }
        return (116.0, out);
    }
    let rows = n.div_ceil(4);
    let mut out = Vec::new();
    for r in 0..rows {
        let k = (n - r * 4).min(4);
        let start = 12.0 + (312.0 - k as f64 * 78.0) / 2.0;
        for i in 0..k {
            out.push((start + i as f64 * 78.0, r as f64 * 116.0, 78.0, 112.0));
        }
    }
    let strip = rows as f64 * 112.0 + (rows as f64 - 1.0) * 4.0;
    (strip, out)
}

/// The first `n` vendors. Vendors 0 and 4 both sit at 80%, so row two can be
/// compared with row one.
fn many(n: usize) -> Vec<Row> {
    let pcts = [80u8, 100, 90, 95, 80, 70, 85, 65];
    Vendor::ALL[..n]
        .iter()
        .zip(pcts)
        .map(|(vendor, pct)| of(*vendor, plan(pct, pct)))
        .collect()
}

fn capped(remaining: u32, limit: u32) -> Credits {
    Credits {
        remaining_cents: remaining,
        limit_cents: Some(limit),
        currency: Currency::Usd,
        available: true,
        resets: Reset::Unknown,
        kind: CreditKind::UsageCredits,
    }
}

fn credit_row(vendor: Vendor, credits: Credits) -> Row {
    of(vendor, Quota::Credits(credits))
}

fn detail_height(rows: &[Row], vendor: Vendor) -> f64 {
    let (_, parts) = menu::preview_layout(rows, at(NOW), &ALL);
    parts
        .iter()
        .find(|(part, _)| *part == Part::Detail(vendor))
        .unwrap_or_else(|| panic!("no detail for {vendor:?}: {parts:?}"))
        .1
        .size
        .height
}

#[test]
fn gauge_grid_is_the_contract_grid() {
    let (strip, empty) = gauge_grid(0);
    assert_eq!(strip, 0.0);
    assert!(empty.is_empty());
    for n in 1..=8 {
        let (want_strip, want_cells) = cells(n);
        let (strip, got) = gauge_grid(n);
        assert_eq!(strip, want_strip, "{n} vendors");
        let got: Vec<_> = got
            .into_iter()
            .map(|c| (c.x, c.y, c.width, c.height))
            .collect();
        assert_eq!(got, want_cells, "{n} vendors");
    }
    assert_eq!(gauge_grid(5).0, 228.0);
}

#[test]
fn five_to_eight_vendors_use_the_grid_in_all_three_states() {
    for n in 5..=8 {
        let rows = many(n);
        let (strip, cells) = cells(n);
        assert_eq!(strip, 228.0, "{n} vendors");
        let heights: Vec<(Vendor, f64)> = rows
            .iter()
            .map(|r| (r.vendor, detail_height(&rows, r.vendor)))
            .collect();
        let states = [
            (Disclosure::Collapsed, vec![]),
            (Disclosure::Single(rows[4].vendor), vec![rows[4].vendor]),
            (Disclosure::All, rows.iter().map(|r| r.vendor).collect()),
        ];
        for (disclosure, open) in states {
            let (size, parts) = menu::preview_layout(&rows, at(NOW), &view(disclosure, None));
            let mut want: Vec<(Part, NSRect)> = rows
                .iter()
                .zip(&cells)
                .map(|(row, c)| (Part::Column(row.vendor), frame(c.0, c.1, c.2, c.3)))
                .collect();
            let mut y = strip;
            for vendor in open {
                let h = heights.iter().find(|(v, _)| *v == vendor).unwrap().1;
                want.push((Part::Detail(vendor), frame(0.0, y, WIDTH, h)));
                y += h;
            }
            want.push((Part::Toggle, frame(0.0, y, WIDTH, TOGGLE)));
            assert_eq!(parts, want, "{n} vendors {disclosure:?}");
            assert_eq!(size, NSSize::new(WIDTH, y + TOGGLE), "{n} vendors");
        }
    }
}

#[test]
fn one_to_four_vendors_keep_the_one_row_of_116() {
    for n in 1..=4 {
        let rows = many(n);
        let (strip, cells) = cells(n);
        assert_eq!(strip, 116.0, "{n} vendors");
        let (size, parts) = menu::preview_layout(&rows, at(NOW), &Preview::default());
        let mut want: Vec<(Part, NSRect)> = rows
            .iter()
            .zip(&cells)
            .map(|(row, c)| (Part::Column(row.vendor), frame(c.0, c.1, c.2, c.3)))
            .collect();
        want.push((Part::Toggle, frame(0.0, 116.0, WIDTH, TOGGLE)));
        assert_eq!(parts, want, "{n} vendors");
        assert_eq!(size, NSSize::new(WIDTH, 116.0 + TOGGLE));
    }
}

#[test]
fn a_vendor_without_plan_limits_takes_no_cell() {
    let rows = [
        of(Vendor::Claude, plan(80, 80)),
        of(Vendor::Codex, Quota::NoPlanLimits),
        of(Vendor::Antigravity, plan(70, 70)),
        of(Vendor::OpenCode, plan(90, 90)),
        of(Vendor::Omp, plan(60, 60)),
    ];
    let (strip, cells) = cells(4);
    assert_eq!(strip, 116.0);
    // The row without limits has no gauge cell but keeps its detail row.
    let detail = detail_height(&rows, Vendor::Codex);
    let (size, parts) = menu::preview_layout(&rows, at(NOW), &Preview::default());
    let want: Vec<(Part, NSRect)> = [
        Vendor::Claude,
        Vendor::Antigravity,
        Vendor::OpenCode,
        Vendor::Omp,
    ]
    .into_iter()
    .zip(&cells)
    .map(|(vendor, c)| (Part::Column(vendor), frame(c.0, c.1, c.2, c.3)))
    .chain([
        (Part::Detail(Vendor::Codex), frame(0.0, 116.0, WIDTH, detail)),
        (
            Part::Toggle,
            frame(0.0, 116.0 + detail, WIDTH, TOGGLE),
        ),
    ])
    .collect();
    assert_eq!(parts, want);
    assert_eq!(size, NSSize::new(WIDTH, 116.0 + detail + TOGGLE));
}

#[test]
fn a_second_row_gauge_fills_from_its_cell_top_in_its_own_colour() {
    everywhere(|theme| {
        let rows = many(6);
        let (_, grid) = cells(6);
        let shot = shoot(&rows, &Preview::default(), theme);
        let fill = gauge_fill_height(80);
        for (vendor, cell) in [(Vendor::Claude, grid[0]), (Vendor::Omp, grid[4])] {
            let cell_top = cell.1;
            let top = cell_top + 52.0 - fill;
            let want = filled(theme, theme.vendor(vendor), 0.92);
            let what = format!("{vendor:?} {theme:?}");
            assert_px(shot.gauge(vendor, top + 3.0), want, 6.0, &what);
            assert_px(shot.gauge(vendor, top - 3.0), theme.well(), 6.0, &what);
            // Forty points below the cell's top is the same place in each row.
            assert_px(shot.gauge(vendor, cell_top + 40.0), want, 6.0, &what);
        }
        assert_eq!(grid[4].1, 116.0);
    });
}

/// A point of a column's capsule with nothing drawn over it, in any row.
fn column_point_at(shot: &Shot, vendor: Vendor) -> Px {
    let f = shot.column(vendor);
    shot.canvas.at(f.origin.x + 6.0, f.origin.y + 40.0)
}

#[test]
fn hovering_a_second_row_gauge_dims_both_rows_and_changes_nothing_else() {
    everywhere(|theme| {
        let rows = many(6);
        let vendor = Vendor::Omp;
        let (_, grid) = cells(6);
        let base = shoot(&rows, &ALL, theme);
        let hot = shoot(&rows, &view(Disclosure::All, Some(vendor)), theme);
        assert_eq!(hot.parts, base.parts);
        let f = hot.column(vendor);
        assert_eq!(
            (f.origin.x, f.origin.y, f.size.width, f.size.height),
            (grid[4].0, 116.0, 78.0, 112.0)
        );
        let capsule = capsule_of(Part::Column(vendor), f);
        assert_eq!(capsule.1 - capsule.0, 72.0, "{theme:?}");
        assert_eq!(capsule.3 - capsule.2, 106.0, "{theme:?}");

        let want = over(theme.vendor(vendor), theme.capsule(false).0, theme.bg());
        assert_px(column_point_at(&hot, vendor), want, 2.0, "row two capsule");
        assert_px(detail_point(&hot, vendor), want, 2.0, "detail capsule");
        assert_px(column_point_at(&base, vendor), theme.bg(), 1.0, "no capsule");

        let dimmed = |v: Vendor| filled(theme, theme.vendor(v), 0.92 * 0.70);
        assert_px(hot.gauge(Vendor::Claude, 40.0), dimmed(Vendor::Claude), 5.0, "row one");
        assert_px(hot.gauge(Vendor::Kimi, 146.0), dimmed(Vendor::Kimi), 5.0, "row two");
        assert_px(hot.gauge(vendor, 156.0), filled(theme, theme.vendor(vendor), 0.92), 6.0, "own");

        let lit = [
            capsule_of(Part::Column(vendor), hot.frame(Part::Column(vendor))),
            capsule_of(Part::Detail(vendor), hot.frame(Part::Detail(vendor))),
        ];
        for (x, y, before) in base.canvas.area(0.0, WIDTH, 0.0, base.size.height) {
            if lit.iter().any(|c| inside(*c, x, y)) {
                continue;
            }
            let in_a_gauge = rows.iter().enumerate().any(|(i, _)| {
                let c = grid[i];
                (x - (c.0 + c.2 / 2.0)).abs() < 9.0
                    && y > grid[i].1 + 7.0
                    && y < grid[i].1 + 53.0
            });
            if in_a_gauge {
                continue;
            }
            assert_eq!(
                hot.canvas.at(x, y),
                before,
                "{vendor:?} changed {x},{y} {theme:?}"
            );
        }
    });
}

#[test]
fn a_selected_second_row_gauge_has_a_capsule_and_dims_the_other_rows() {
    everywhere(|theme| {
        let rows = many(6);
        let vendor = Vendor::Kimi;
        let (_, grid) = cells(6);
        let shot = shoot(&rows, &view(Disclosure::Single(vendor), None), theme);
        let f = shot.column(vendor);
        assert_eq!(
            (f.origin.x, f.origin.y),
            (grid[5].0, 116.0),
            "{theme:?}"
        );
        let capsule = capsule_of(Part::Column(vendor), f);
        assert_eq!((capsule.1 - capsule.0, capsule.3 - capsule.2), (72.0, 106.0));
        let want = over(theme.vendor(vendor), theme.capsule(false).0, theme.bg());
        assert_px(column_point_at(&shot, vendor), want, 2.0, "selected capsule");
        assert_px(detail_point(&shot, vendor), theme.bg(), 1.0, "no detail capsule");
        let dimmed = |v: Vendor| filled(theme, theme.vendor(v), 0.92 * 0.70);
        assert_px(shot.gauge(Vendor::Claude, 40.0), dimmed(Vendor::Claude), 5.0, "row one");
        assert_px(shot.gauge(Vendor::Omp, 156.0), dimmed(Vendor::Omp), 5.0, "row two");
        assert_px(
            shot.gauge(vendor, 146.0),
            filled(theme, theme.vendor(vendor), 0.92),
            6.0,
            "own gauge",
        );
    });
}

#[test]
fn there_is_no_divider_between_the_rows_and_one_at_the_end_of_the_strip() {
    everywhere(|theme| {
        let s = theme.scale as usize;
        let shot = shoot(&many(6), &Preview::default(), theme);
        // The last points of row one and the 4 pt gap are empty.
        for y in [108.0, 110.0, 112.0, 114.0, 115.0] {
            for x in [16.0, 60.0, 168.0, 250.0, 319.0] {
                assert_px(
                    shot.canvas.at(x, y),
                    theme.bg(),
                    1.0,
                    &format!("divider at {x},{y} {theme:?}"),
                );
            }
        }
        let row = 228 * s - 1;
        let line = shot.canvas.pixel(168 * s, row);
        assert!(diff(line, theme.bg()) > 8.0, "no divider {theme:?}");
        assert_px(shot.canvas.pixel(16 * s, row), line, 2.0, "left end");
        assert_px(shot.canvas.pixel(320 * s - 1, row), line, 2.0, "right end");
        assert_px(shot.canvas.pixel(15 * s, row), theme.bg(), 1.0, "before");
        assert_px(shot.canvas.pixel(320 * s, row), theme.bg(), 1.0, "after");
        assert_px(shot.canvas.pixel(168 * s, row + 1), theme.bg(), 1.0, "below");
        assert_px(shot.canvas.pixel(168 * s, row - 1), theme.bg(), 1.0, "above");
    });
}

#[test]
fn a_capped_credit_fills_its_gauge_and_meter_to_the_percentage() {
    everywhere(|theme| {
        let rows = [credit_row(Vendor::OpenCode, capped(2500, 5000))];
        let shot = shoot(&rows, &ALL, theme);
        let want = filled(theme, theme.vendor(Vendor::OpenCode), 0.92);
        let fill = gauge_fill_height(50);
        assert_px(shot.gauge(Vendor::OpenCode, 52.0 - fill + 3.0), want, 6.0, "gauge");
        assert_px(
            shot.gauge(Vendor::OpenCode, 52.0 - fill - 3.0),
            theme.well(),
            6.0,
            "gauge well",
        );
        let meters = shot.meters(Vendor::OpenCode, theme);
        assert_eq!(meters.len(), 1, "{meters:?} {theme:?}");
        let y = meters[0];
        assert_px(shot.canvas.at(80.0, y), want, 6.0, "meter fill");
        assert_px(shot.canvas.at(120.0, y), want, 6.0, "meter fill");
        assert_px(shot.canvas.at(132.0, y), theme.well(), 6.0, "meter well");
        assert_px(shot.canvas.at(174.0, y), theme.well(), 6.0, "meter well");
    });
}

#[test]
fn a_low_capped_credit_is_red_at_forty_percent() {
    everywhere(|theme| {
        let rows = [credit_row(Vendor::OpenCode, capped(80, 200))];
        let shot = shoot(&rows, &ALL, theme);
        assert_px(shot.gauge(Vendor::OpenCode, 49.0), theme.red(), 6.0, "gauge");
        assert_red_text(
            &gauge_number(&shot, theme, Vendor::OpenCode),
            "gauge number",
        );
        let meters = shot.meters(Vendor::OpenCode, theme);
        assert_eq!(meters.len(), 1, "{meters:?} {theme:?}");
        let y = meters[0];
        assert_px(shot.canvas.at(80.0, y), theme.red(), 6.0, "meter");
        let value = ink(&shot, theme, 188.0, 242.0, y - 10.0, y + 10.0);
        assert_red_text(&value, "the value");
        let limit = ink(&shot, theme, 252.0, 320.0, y - 10.0, y + 10.0);
        assert_red_text(&limit, "the limit");
    });
}

#[test]
fn a_used_up_capped_credit_is_empty_and_never_red() {
    everywhere(|theme| {
        let rows = [credit_row(Vendor::OpenCode, capped(0, 5000))];
        let shot = shoot(&rows, &ALL, theme);
        for y in [11.0, 30.0, 49.0] {
            assert_px(shot.gauge(Vendor::OpenCode, y), theme.well(), 6.0, "gauge well");
        }
        let meters = shot.meters(Vendor::OpenCode, theme);
        assert_eq!(meters.len(), 1, "{meters:?} {theme:?}");
        for y in meters {
            for x in [76.0, 126.0, 174.0] {
                assert_px(shot.canvas.at(x, y), theme.well(), 6.0, "meter well");
            }
        }
        for (x, y, p) in shot.canvas.area(0.0, WIDTH, 0.0, shot.size.height) {
            assert!(chroma(p) <= 14.0, "colour {p:?} at {x},{y} {theme:?}");
        }
    });
}

#[test]
fn a_capped_credit_detail_row_is_as_high_as_one_window() {
    let one_window = of(
        Vendor::Claude,
        Quota::Pools {
            pools: vec![pool(vec![window(
                Label::FiveHour,
                50,
                Reset::Unknown,
                true,
            )])],
            reset_credit: None,
            extra_credits: None,
        },
    );
    let capped_row = credit_row(Vendor::OpenCode, capped(3150, 5000));
    assert_eq!(
        detail_height(&[capped_row], Vendor::OpenCode),
        detail_height(&[one_window], Vendor::Claude)
    );
}

#[test]
fn an_uncapped_vendor_that_is_not_deepseek_keeps_the_orb_and_red_ring() {
    everywhere(|theme| {
        let orb = over(theme.vendor(Vendor::Moonshot), 0.95, theme.bg());
        let rows = [credit_row(Vendor::Moonshot, Credits::prepaid_usd(500, true))];
        let shot = shoot(&rows, &Preview::default(), theme);
        let cx = shot.cx(Vendor::Moonshot);
        for x in [cx - 5.0, cx, cx + 5.0] {
            assert_px(shot.canvas.at(x, 30.0), orb, 5.0, "orb");
        }
        let rows = [credit_row(Vendor::Moonshot, Credits::prepaid_usd(99, true))];
        let shot = shoot(&rows, &Preview::default(), theme);
        for x in [cx - 6.75, cx + 6.75] {
            assert_px(shot.canvas.at(x, 30.25), theme.red(), 8.0, "ring");
        }
        assert_px(shot.canvas.at(cx, 30.0), theme.bg(), 2.0, "hollow");
    });
}

/// A reading over an hour old draws the stub gauge, whose number is tertiary
/// ink whatever its value: a stale credit is grey, never red.
#[test]
fn a_stale_credit_number_is_grey_and_not_red() {
    everywhere(|theme| {
        let shapes = [
            ("$5.00 uncapped", Credits::prepaid_usd(500, true)),
            ("$0.50 uncapped", Credits::prepaid_usd(50, true)),
            ("50% capped", capped(2500, 5000)),
            ("5% capped", capped(250, 5000)),
        ];
        // Same ink as the number of a stale plan vendor in this theme.
        let reference = shoot(
            &[row(Vendor::Claude, plan(50, 50), NOW - 3601)],
            &Preview::default(),
            theme,
        );
        let grey = gauge_number(&reference, theme, Vendor::Claude)[0];
        // A fresh healthy balance is primary ink, and must look different.
        let fresh = shoot(
            &[of(Vendor::OpenCode, Quota::Credits(Credits::prepaid_usd(500, true)))],
            &Preview::default(),
            theme,
        );
        let strong = gauge_number(&fresh, theme, Vendor::OpenCode)[0];
        assert!(
            diff(grey, strong) > 8.0,
            "stale plan {grey:?} against fresh balance {strong:?} {theme:?}"
        );
        for (what, credits) in shapes {
            let stale = row(Vendor::OpenCode, Quota::Credits(credits), NOW - 3601);
            let shot = shoot(&[stale], &Preview::default(), theme);
            let number = gauge_number(&shot, theme, Vendor::OpenCode);
            assert_neutral(&number, &format!("{what} {theme:?}"));
            assert_px(number[0], grey, 2.0, &format!("{what} {theme:?}"));
        }
    });
}

fn plan_with(extra: Option<Credits>) -> Row {
    of(
        Vendor::Claude,
        Quota::Pools {
            pools: vec![pool(vec![window(
                Label::FiveHour,
                80,
                Reset::Unknown,
                true,
            )])],
            reset_credit: None,
            extra_credits: extra,
        },
    )
}

fn usage_credits(remaining: u32, limit: u32) -> Credits {
    capped(remaining, limit)
}

#[test]
fn extra_credits_adds_exactly_22_points_to_the_detail_row() {
    let plain = plan_with(None);
    let healthy = plan_with(Some(usage_credits(1420, 5000)));
    let low = plan_with(Some(Credits::prepaid_usd(50, true)));
    let height = |row: &Row| detail_height(std::slice::from_ref(row), Vendor::Claude);
    assert_eq!(height(&healthy), height(&plain) + 22.0);
    assert_eq!(height(&low), height(&plain) + 22.0);
}

#[test]
fn extra_credits_is_red_only_when_low_and_leaves_the_gauge_and_icon_alone() {
    let deepseek = || credit_row(Vendor::DeepSeek, Credits::prepaid_usd(301, true));
    let plain = [plan_with(None), deepseek()];
    let healthy = [plan_with(Some(usage_credits(1420, 5000))), deepseek()];
    let low = [plan_with(Some(Credits::prepaid_usd(50, true))), deepseek()];

    assert_eq!(
        icon::slots(&plain, at(NOW)),
        icon::slots(&healthy, at(NOW))
    );
    assert_eq!(icon::slots(&plain, at(NOW)), icon::slots(&low, at(NOW)));
    assert_eq!(
        icon::layout(&icon::slots(&plain, at(NOW))).shapes,
        icon::layout(&icon::slots(&low, at(NOW))).shapes
    );

    everywhere(|theme| {
        let base = shoot(&plain, &ALL, theme);
        let healthy = shoot(&healthy, &ALL, theme);
        let low = shoot(&low, &ALL, theme);
        for shot in [&healthy, &low] {
            assert_eq!(
                shot.canvas.area(0.0, WIDTH, 0.0, STRIP),
                base.canvas.area(0.0, WIDTH, 0.0, STRIP),
                "the gauges moved {theme:?}"
            );
        }
        let band = |shot: &Shot| {
            let f = shot.frame(Part::Detail(Vendor::Claude));
            ink(
                shot,
                theme,
                16.0,
                320.0,
                f.origin.y + 54.0,
                f.origin.y + 78.0,
            )
        };
        assert_neutral(&band(&healthy), "a healthy credit note");
        assert_red_text(&band(&low), "a low credit note");
    });
}

#[test]
fn the_today_line_sits_under_the_gauges_only_with_a_fresh_count() {
    let rows = many(3);
    let counts = Activity {
        sessions: 6,
        more: false,
        requests: Some(65),
    };
    let fresh = [(rows[0].vendor, counts, at(NOW))];
    let (size, parts) =
        menu::preview_layout_with_activity(&rows, &fresh, at(NOW), &Preview::default());
    let (_, cells) = cells(3);
    let mut want: Vec<(Part, NSRect)> = rows
        .iter()
        .zip(&cells)
        .map(|(row, c)| (Part::Column(row.vendor), frame(c.0, c.1, c.2, c.3)))
        .collect();
    want.push((Part::Empty, frame(0.0, 116.0, WIDTH, menu::TODAY_HEIGHT)));
    want.push((
        Part::Toggle,
        frame(0.0, 116.0 + menu::TODAY_HEIGHT, WIDTH, TOGGLE),
    ));
    assert_eq!(parts, want);
    assert_eq!(size, NSSize::new(WIDTH, 116.0 + 26.0 + TOGGLE));

    // A count over an hour old, or for a vendor not in the menu, shows nothing.
    for activity in [
        [(rows[0].vendor, counts, at(NOW - 3601))],
        [(Vendor::Moonshot, counts, at(NOW))],
    ] {
        let (size, _) =
            menu::preview_layout_with_activity(&rows, &activity, at(NOW), &Preview::default());
        assert_eq!(size, NSSize::new(WIDTH, 116.0 + TOGGLE));
    }
    // Nothing at all without vendors.
    let (_, parts) = menu::preview_layout_with_activity(&[], &fresh, at(NOW), &Preview::default());
    assert_eq!(parts.len(), 1);
}
