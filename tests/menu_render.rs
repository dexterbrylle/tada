//! Draws `menu::preview` into sRGB bitmaps and checks pixels. Points are
//! measured from the top left, like `preview_layout`.
mod common;

use ai_quota::menu::{self, gauge_columns, gauge_fill_height, Part, Preview};
use ai_quota::model::{Disclosure, Label, Quota, Reset, Vendor};
use common::shot::*;
use common::*;
use objc2_app_kit::{NSColor, NSCompositingOperation, NSImageCacheMode, NSRectFillUsingOperation};
use objc2_foundation::{NSPoint, NSRect, NSSize};


// ---------------------------------------------------------------- harness

#[test]
fn the_bitmap_is_srgb_and_follows_the_appearance() {
    for scale in [1.0, 2.0] {
        let canvas = Canvas::new(NSSize::new(20.0, 20.0), scale, Some(0), || {
            srgb([0xE8, 0x7D, 0x5A], 1.0).setFill();
            // Bottom-left coordinates: this is the top-left quarter.
            NSRectFillUsingOperation(
                NSRect::new(NSPoint::new(0.0, 10.0), NSSize::new(10.0, 10.0)),
                NSCompositingOperation::SourceOver,
            );
        });
        assert_px(canvas.at(5.0, 5.0), hex(0xE87D5A), 1.0, "top left");
        assert_px(canvas.at(5.0, 15.0), hex(0), 1.0, "bottom left");
    }
    let label = |dark| Theme { dark, scale: 1.0 }.swatch(NSColor::labelColor);
    assert!(diff(label(true), label(false)) > 100.0);
}

#[test]
fn layout_parts_in_all_three_states() {
    let rows = four();
    let all = layout(&rows, &ALL).1;
    let detail_height = |v| {
        all.iter()
            .find(|(p, _)| *p == Part::Detail(v))
            .unwrap_or_else(|| panic!("no detail for {v:?}"))
            .1
            .size
            .height
    };
    let cases: [(Disclosure, &[Vendor]); 3] = [
        (Disclosure::Collapsed, &[]),
        (Disclosure::Single(Vendor::Codex), &[Vendor::Codex]),
        (Disclosure::All, &FOUR),
    ];
    for (disclosure, open) in cases {
        let (size, parts) = layout(&rows, &view(disclosure, None));
        let mut want: Vec<(Part, NSRect)> = FOUR
            .into_iter()
            .zip(gauge_columns(4))
            .map(|(v, (x, w))| (Part::Column(v), frame(x, 0.0, w, STRIP)))
            .collect();
        let mut y = STRIP;
        for &v in open {
            let h = detail_height(v);
            want.push((Part::Detail(v), frame(0.0, y, WIDTH, h)));
            y += h;
        }
        want.push((Part::Toggle, frame(0.0, y, WIDTH, TOGGLE)));
        assert_eq!(parts, want, "{disclosure:?}");
        assert_eq!(size, NSSize::new(WIDTH, y + TOGGLE), "{disclosure:?}");
    }
}

#[test]
fn hover_does_not_move_anything() {
    let rows = four();
    for disclosure in [Disclosure::Collapsed, Disclosure::All] {
        let plain = layout(&rows, &view(disclosure, None));
        let hovered = Preview {
            disclosure,
            hovered: Some(Vendor::Codex),
            toggle_hovered: true,
        };
        assert_eq!(layout(&rows, &hovered), plain);
    }
}

#[test]
fn layout_leaves_out_the_column_of_a_vendor_without_limits() {
    let rows = [
        of(Vendor::Claude, plan(80, 90)),
        of(Vendor::Codex, Quota::NoPlanLimits),
        unread(Vendor::Antigravity),
    ];
    let (size, parts) = layout(&rows, &Preview::default());
    let kinds: Vec<Part> = parts.iter().map(|p| p.0).collect();
    assert_eq!(
        kinds,
        [
            Part::Column(Vendor::Claude),
            Part::Column(Vendor::Antigravity),
            Part::Detail(Vendor::Codex),
            Part::Toggle
        ]
    );
    for (i, (x, w)) in gauge_columns(2).into_iter().enumerate() {
        assert_eq!(parts[i].1, frame(x, 0.0, w, STRIP));
    }
    let h = parts[2].1.size.height;
    assert_eq!(parts[2].1, frame(0.0, STRIP, WIDTH, h));
    assert_eq!(parts[3].1, frame(0.0, STRIP + h, WIDTH, TOGGLE));
    assert_eq!(size, NSSize::new(WIDTH, STRIP + h + TOGGLE));
}

#[test]
fn no_rows_means_only_the_empty_part() {
    let (size, parts) = layout(&[], &Preview::default());
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert_eq!(parts[0], (Part::Empty, frame(0.0, 0.0, WIDTH, size.height)));
    assert_eq!(size.width, WIDTH);
    everywhere(|theme| {
        let shot = shoot(&[], &Preview::default(), theme);
        let area = shot.canvas.area(16.0, 320.0, 0.0, size.height);
        assert!(area.iter().any(|p| diff(p.2, theme.bg()) > 40.0));
    });
}

#[test]
fn the_image_has_no_background() {
    everywhere(|theme| {
        let image = menu::preview(&four(), at(NOW), &Preview::default());
        image.setCacheMode(NSImageCacheMode::Never);
        let size = image.size();
        let mut canvas = None;
        in_appearance(theme.dark, || {
            canvas = Some(Canvas::new(size, theme.scale, None, || {
                image.drawInRect(NSRect::new(NSPoint::ZERO, size))
            }));
        });
        let canvas = canvas.unwrap();
        for (x, y) in [(1.0, 1.0), (334.0, 1.0), (1.0, 114.0), (200.0, 130.0)] {
            assert_eq!(canvas.alpha_at(x, y), 0, "at {x},{y} {theme:?}");
        }
    });
}

// ---------------------------------------------------------------- fills

#[test]
fn healthy_gauges_and_meters_use_the_vendor_colour() {
    everywhere(|theme| {
        let shot = shoot(&four(), &ALL, theme);
        for (v, y) in [(Vendor::Claude, 40.0), (Vendor::Codex, 30.0)] {
            let want = filled(theme, theme.vendor(v), 0.92);
            assert_px(shot.gauge(v, y), want, 6.0, &format!("{v:?} {theme:?}"));
            let meters = shot.meters(v, theme);
            assert_eq!(meters.len(), 2, "{v:?} meters {meters:?} {theme:?}");
            for y in meters {
                assert_px(shot.canvas.at(80.0, y), want, 6.0, &format!("{v:?} meter"));
            }
        }
        // Claude is at 80%: above the fill the well is empty.
        assert_px(shot.gauge(Vendor::Claude, 11.0), theme.well(), 6.0, "well");
        // The 90% weekly meter stops short of the right end.
        let weekly = shot.meters(Vendor::Claude, theme)[1];
        assert_px(
            shot.canvas.at(174.0, weekly),
            theme.well(),
            6.0,
            "meter well",
        );
        // The DeepSeek orb has no well under it.
        let orb = over(theme.vendor(Vendor::DeepSeek), 0.95, theme.bg());
        assert_px(shot.gauge(Vendor::DeepSeek, 30.0), orb, 5.0, "orb");
        assert_px(
            shot.gauge(Vendor::DeepSeek, 11.0),
            theme.bg(),
            2.0,
            "no well",
        );
    });
}

#[test]
fn antigravity_gauge_runs_bottom_to_top() {
    everywhere(|theme| {
        let shot = shoot(&four(), &ALL, theme);
        for y in [49.5, 40.0, 26.0, 18.0, 10.5] {
            // The centre of the sampled pixel, as a fraction up the full well.
            let centre = ((y * theme.scale).floor() + 0.5) / theme.scale;
            let colour = stops(theme, &THREE, (52.0 - centre) / 44.0);
            let want = filled(theme, colour, 0.92);
            let got = shot.gauge(Vendor::Antigravity, y);
            assert_px(got, want, 12.0, &format!("y={y} {theme:?}"));
        }
    });
}

#[test]
fn antigravity_meters_run_left_to_right() {
    type Pools<'a> = &'a [(Option<&'a str>, u8)];
    type Gradients<'a> = &'a [&'a [(f64, u32, u32)]];
    let cases: [(Pools, Gradients); 2] = [
        (
            &[(Some("Gemini"), 100), (Some("Claude and GPT"), 100)],
            &[&GEMINI, &OTHER_POOL],
        ),
        (&[(None, 100)], &[&THREE]),
    ];
    everywhere(|theme| {
        for (pools, gradients) in cases {
            let rows = [of(Vendor::Antigravity, agy(pools))];
            let shot = shoot(&rows, &ALL, theme);
            let meters = shot.meters(Vendor::Antigravity, theme);
            assert_eq!(meters.len(), gradients.len(), "{meters:?} {theme:?}");
            for (y, gradient) in meters.into_iter().zip(gradients) {
                for x in [78.0, 126.0, 174.0] {
                    let centre = ((x * theme.scale).floor() + 0.5) / theme.scale;
                    let colour = stops(theme, gradient, (centre - 74.0) / 104.0);
                    let want = filled(theme, colour, 0.92);
                    let got = shot.canvas.at(x, y);
                    assert_px(got, want, 12.0, &format!("{pools:?} x={x} {theme:?}"));
                }
            }
        }
    });
}

#[test]
fn gauge_fill_rises_from_the_bottom() {
    everywhere(|theme| {
        for pct in [1, 50, 80] {
            let rows = [of(Vendor::Claude, plan(pct, pct))];
            let shot = shoot(&rows, &Preview::default(), theme);
            let top = 52.0 - gauge_fill_height(pct);
            let below = shot.gauge(Vendor::Claude, top + 2.5);
            let above = shot.gauge(Vendor::Claude, top - 2.0);
            assert!(diff(below, theme.well()) > 40.0, "{pct}% fill {theme:?}");
            assert_px(above, theme.well(), 5.0, "above the fill");
        }
    });
}

// ---------------------------------------------------------------- low quota

#[test]
fn fourteen_and_one_percent_are_red_and_fifteen_is_not() {
    everywhere(|theme| {
        for (v, pct) in [(Vendor::Claude, 14), (Vendor::Codex, 1)] {
            let shot = shoot(&[of(v, plan(pct, pct))], &ALL, theme);
            assert_px(shot.gauge(v, 49.0), theme.red(), 5.0, &format!("{pct}%"));
            let meters = shot.meters(v, theme);
            assert_eq!(meters.len(), 2, "{meters:?}");
            for y in meters {
                if pct == 14 {
                    assert_px(shot.canvas.at(80.0, y), theme.red(), 5.0, "meter");
                } else {
                    // About 1 pt wide, so anti-aliased.
                    let tip = shot.canvas.area(74.0, 76.0, y - 1.0, y + 1.0);
                    assert!(tip.iter().any(|p| reddish(p.2)), "1% meter {theme:?}");
                }
            }
        }
        for v in [Vendor::Claude, Vendor::Codex] {
            let shot = shoot(&[of(v, plan(15, 15))], &ALL, theme);
            let want = filled(theme, theme.vendor(v), 0.92);
            assert_px(shot.gauge(v, 49.0), want, 6.0, "15% gauge");
            for y in shot.meters(v, theme) {
                assert_px(shot.canvas.at(80.0, y), want, 6.0, "15% meter");
            }
        }
    });
}

#[test]
fn low_antigravity_is_red_without_a_gradient() {
    everywhere(|theme| {
        let rows = [of(Vendor::Antigravity, agy(&[(Some("Gemini"), 14)]))];
        let shot = shoot(&rows, &ALL, theme);
        assert_px(
            shot.gauge(Vendor::Antigravity, 49.0),
            theme.red(),
            5.0,
            "gauge",
        );
        let y = shot.meters(Vendor::Antigravity, theme)[0];
        assert_px(shot.canvas.at(80.0, y), theme.red(), 5.0, "meter");
    });
}

#[test]
fn used_up_has_an_empty_well_and_no_colour() {
    everywhere(|theme| {
        for v in [Vendor::Claude, Vendor::Antigravity] {
            let shot = shoot(&[of(v, plan(0, 0))], &ALL, theme);
            for y in [11.0, 30.0, 49.0] {
                assert_px(shot.gauge(v, y), theme.well(), 5.0, "gauge well");
            }
            let meters = shot.meters(v, theme);
            assert_eq!(meters.len(), 2, "{meters:?}");
            for y in meters {
                for x in [76.0, 126.0, 174.0] {
                    assert_px(shot.canvas.at(x, y), theme.well(), 5.0, "meter well");
                }
            }
            // Nothing at all is coloured: not the number, not "Used up".
            for (x, y, p) in shot.canvas.area(0.0, WIDTH, 0.0, shot.size.height) {
                assert!(chroma(p) <= 14.0, "colour {p:?} at {x},{y} {theme:?}");
            }
        }
    });
}

#[test]
fn numbers_have_no_hue_when_healthy() {
    everywhere(|theme| {
        let shot = shoot(&four(), &ALL, theme);
        for v in FOUR {
            assert_neutral(&gauge_number(&shot, theme, v), &format!("{v:?} {theme:?}"));
        }
        for v in [Vendor::Claude, Vendor::Codex] {
            for y in shot.meters(v, theme) {
                let value = ink(&shot, theme, 188.0, 242.0, y - 10.0, y + 10.0);
                assert_neutral(&value, "detail value");
            }
        }
        assert_neutral(&balance_readout(&shot, theme), "balance");
    });
}

#[test]
fn numbers_are_red_when_low() {
    everywhere(|theme| {
        let rows = [
            of(Vendor::Claude, plan(14, 1)),
            of(Vendor::DeepSeek, balance(62, true)),
        ];
        let shot = shoot(&rows, &ALL, theme);
        for v in [Vendor::Claude, Vendor::DeepSeek] {
            assert_red_text(&gauge_number(&shot, theme, v), &format!("{v:?} {theme:?}"));
        }
        for y in shot.meters(Vendor::Claude, theme) {
            let value = ink(&shot, theme, 188.0, 242.0, y - 10.0, y + 10.0);
            assert_red_text(&value, "detail value");
            let reset = ink(&shot, theme, 252.0, 320.0, y - 10.0, y + 10.0);
            assert_neutral(&reset, "reset time");
        }
        assert_red_text(&balance_readout(&shot, theme), "balance");
    });
}

#[test]
fn a_low_or_unavailable_balance_is_a_red_ring() {
    everywhere(|theme| {
        let orb = over(theme.vendor(Vendor::DeepSeek), 0.95, theme.bg());
        for (cents, available, low) in [(99, true, true), (500, false, true), (100, true, false)] {
            let rows = [of(Vendor::DeepSeek, balance(cents, available))];
            let shot = shoot(&rows, &Preview::default(), theme);
            let cx = shot.cx(Vendor::DeepSeek);
            let what = format!("{cents} {available} {theme:?}");
            if low {
                // On the stroke, left and right of the hollow centre.
                for x in [cx - 6.75, cx + 6.75] {
                    assert_px(shot.canvas.at(x, 30.25), theme.red(), 8.0, &what);
                }
                assert_px(shot.canvas.at(cx, 30.0), theme.bg(), 2.0, &what);
            } else {
                for x in [cx - 5.0, cx, cx + 5.0] {
                    assert_px(shot.canvas.at(x, 30.0), orb, 5.0, &what);
                }
            }
        }
    });
}

#[test]
fn nothing_is_orange() {
    everywhere(|theme| {
        let orange = theme.swatch(NSColor::systemOrangeColor);
        let red = theme.red();
        let rows = [
            of(Vendor::Claude, plan(14, 1)),
            of(Vendor::Codex, plan(8, 8)),
            of(Vendor::Antigravity, agy(&[(Some("Gemini"), 12)])),
            of(Vendor::DeepSeek, balance(62, true)),
        ];
        let shot = shoot(&rows, &ALL, theme);
        for (x, y, p) in shot.canvas.area(0.0, WIDTH, 0.0, shot.size.height) {
            assert!(
                diff(p, orange) > 16.0 || diff(p, red) < diff(p, orange),
                "orange {p:?} at {x},{y} {theme:?}"
            );
        }
    });
}

// ---------------------------------------------------------------- failed and captions

#[test]
fn a_failed_row_is_dimmed() {
    everywhere(|theme| {
        let rows = [
            failed(of(Vendor::Claude, plan(80, 80))),
            failed(of(Vendor::Codex, plan(14, 14))),
            failed(of(Vendor::DeepSeek, balance(301, true))),
        ];
        let shot = shoot(&rows, &ALL, theme);
        let claude = filled(theme, theme.vendor(Vendor::Claude), 0.92 * 0.46);
        assert_px(shot.gauge(Vendor::Claude, 40.0), claude, 5.0, "gauge");
        let red = over(theme.red(), 0.46, theme.well());
        assert_px(shot.gauge(Vendor::Codex, 49.0), red, 5.0, "low gauge");
        let orb = over(theme.vendor(Vendor::DeepSeek), 0.95 * 0.46, theme.bg());
        assert_px(shot.gauge(Vendor::DeepSeek, 30.0), orb, 5.0, "orb");

        // The error line also crosses x = 170, so take the meter positions
        // from a healthy shot of the same vendor.
        let healthy = shoot(&[of(Vendor::Claude, plan(80, 80))], &ALL, theme);
        let top = shot.frame(Part::Detail(Vendor::Claude)).origin.y;
        let healthy_top = healthy.frame(Part::Detail(Vendor::Claude)).origin.y;
        for healthy_y in healthy.meters(Vendor::Claude, theme) {
            let y = healthy_y - healthy_top + top;
            assert_px(shot.canvas.at(80.0, y), claude, 5.0, "meter");
            let strongest = |s: &Shot, y: f64| {
                let text = ink(s, theme, 188.0, 242.0, y - 10.0, y + 10.0);
                diff(text[0], theme.bg())
            };
            assert!(
                strongest(&shot, y) < strongest(&healthy, healthy_y) * 0.8,
                "readout not dimmed {theme:?}"
            );
        }
    });
}

#[test]
fn the_third_line_under_a_gauge() {
    let silent = pools(vec![pool(vec![window(
        Label::FiveHour,
        50,
        Reset::Unknown,
        true,
    )])]);
    let cases = [
        (of(Vendor::Claude, plan(50, 50)), true),
        (of(Vendor::DeepSeek, balance(301, true)), true),
        (failed(unread(Vendor::Codex)), true),
        (unread(Vendor::Codex), false),
        (of(Vendor::Claude, silent), false),
    ];
    everywhere(|theme| {
        for (row, shown) in &cases {
            let shot = shoot(std::slice::from_ref(row), &Preview::default(), theme);
            let inked = shot
                .canvas
                .area(16.0, 320.0, 92.0, 105.0)
                .iter()
                .any(|p| diff(p.2, theme.bg()) > 30.0);
            assert_eq!(inked, *shown, "{row:?} {theme:?}");
        }
    });
}

#[test]
fn hovering_lights_the_column_and_the_detail_and_nothing_else() {
    everywhere(|theme| {
        for v in FOUR {
            let rows = four();
            let base = shoot(&rows, &ALL, theme);
            let hot = shoot(&rows, &view(Disclosure::All, Some(v)), theme);
            assert_eq!(hot.parts, base.parts);
            let lit = [Part::Column(v), Part::Detail(v)].map(|p| capsule_of(p, base.frame(p)));
            // The other gauges dim, which is checked elsewhere.
            let others: Vec<f64> = FOUR
                .into_iter()
                .filter(|o| *o != v)
                .map(|o| base.cx(o))
                .collect();
            let (fill, border) = theme.capsule(false);
            let edge = 1.0 - (1.0 - fill) * (1.0 - border);
            let accent = theme.vendor(v);
            let one = 1.0 / theme.scale;

            for (x, y, before) in base.canvas.area(0.0, WIDTH, 0.0, base.size.height) {
                let after = hot.canvas.at(x, y);
                let dimmed = others.iter().any(|cx| (x - cx).abs() < 9.0) && y > 7.0 && y < 53.0;
                if dimmed {
                    continue;
                }
                let Some(c) = lit.iter().find(|c| inside(**c, x, y)) else {
                    assert_eq!(after, before, "{v:?} outside at {x},{y} {theme:?}");
                    continue;
                };
                let on_edge = !inside((c.0 + one, c.1 - one, c.2 + one, c.3 - one), x, y)
                    // The corners are rounded, so the border turns inwards there.
                    || ((x < c.0 + 8.0 || x > c.1 - 8.0) && (y < c.2 + 8.0 || y > c.3 - 8.0));
                let alpha = if on_edge { edge } else { fill };
                // No channel moves more than the capsule could move any pixel.
                let limit = alpha * diff(accent, [0.0; 3]).max(diff(accent, [255.0; 3])) + 3.0;
                assert!(
                    diff(after, before) <= limit,
                    "{v:?} at {x},{y}: {before:?} to {after:?} {theme:?}"
                );
            }

            let want = over(accent, fill, theme.bg());
            let what = format!("{v:?} {theme:?}");
            assert_px(column_point(&hot, v), want, 2.0, &what);
            assert_px(detail_point(&hot, v), want, 2.0, &what);
            assert_px(column_point(&base, v), theme.bg(), 1.0, &what);
            assert_px(detail_point(&base, v), theme.bg(), 1.0, &what);

            // The border is one device pixel inside the capsule's edge.
            for c in lit {
                let x = (c.0 + c.1) / 2.0;
                let line = hot.canvas.at(x, c.2 + one / 2.0);
                let below = hot.canvas.at(x, c.2 + one * 1.5);
                assert_px(below, want, 2.0, &format!("{what} inside the border"));
                // Stroke alone, or stroke over the fill.
                let alone = over(accent, border, theme.bg());
                let stacked = over(accent, border, want);
                for i in 0..3 {
                    let lo = alone[i].min(stacked[i]) - 2.0;
                    let hi = alone[i].max(stacked[i]) + 2.0;
                    assert!(line[i] >= lo && line[i] <= hi, "{what} border {line:?}");
                }
            }
        }
    });
}

#[test]
fn an_open_vendor_has_a_column_capsule_but_no_detail_capsule() {
    everywhere(|theme| {
        let v = Vendor::Claude;
        let rows = four();
        let state = Disclosure::Single(v);
        let lit = |boosted, accent| over(accent, theme.capsule(boosted).0, theme.bg());
        let claude = theme.vendor(v);

        let open = shoot(&rows, &view(state, None), theme);
        assert_px(column_point(&open, v), lit(false, claude), 2.0, "open");
        assert_px(detail_point(&open, v), theme.bg(), 1.0, "open detail");

        let both = shoot(&rows, &view(state, Some(v)), theme);
        assert_px(column_point(&both, v), lit(true, claude), 1.6, "boosted");
        assert_px(detail_point(&both, v), lit(false, claude), 1.6, "detail");

        let other = shoot(&rows, &view(state, Some(Vendor::Codex)), theme);
        assert_px(
            column_point(&other, v),
            lit(false, claude),
            2.0,
            "still open",
        );
        let codex = lit(false, theme.vendor(Vendor::Codex));
        assert_px(column_point(&other, Vendor::Codex), codex, 2.0, "hovered");
        assert_px(detail_point(&other, v), theme.bg(), 1.0, "not hovered");

        let all = shoot(&rows, &ALL, theme);
        for v in FOUR {
            assert_px(column_point(&all, v), theme.bg(), 1.0, "no capsule");
        }
    });
}

#[test]
fn other_gauges_dim_but_their_text_does_not() {
    everywhere(|theme| {
        let rows = four();
        let base = shoot(&rows, &Preview::default(), theme);
        let focus = Vendor::Claude;
        for preview in [
            view(Disclosure::Collapsed, Some(focus)),
            view(Disclosure::Single(focus), None),
            view(Disclosure::Single(Vendor::Codex), Some(focus)),
        ] {
            let shot = shoot(&rows, &preview, theme);
            let what = format!("{preview:?} {theme:?}");
            let own = filled(theme, theme.vendor(focus), 0.92);
            // Its own capsule is under the well, so allow for that.
            assert_px(shot.gauge(focus, 40.0), own, 8.0, &what);
            // Codex keeps a capsule when it is the open one.
            if preview.disclosure != Disclosure::Single(Vendor::Codex) {
                let codex = filled(theme, theme.vendor(Vendor::Codex), 0.92 * 0.70);
                assert_px(shot.gauge(Vendor::Codex, 30.0), codex, 5.0, &what);
            }
            let colour = stops(theme, &THREE, (52.0 - 26.25) / 44.0);
            let agy = filled(theme, colour, 0.92 * 0.70);
            assert_px(shot.gauge(Vendor::Antigravity, 26.0), agy, 12.0, &what);
            let orb = over(theme.vendor(Vendor::DeepSeek), 0.95 * 0.70, theme.bg());
            assert_px(shot.gauge(Vendor::DeepSeek, 30.0), orb, 5.0, &what);

            for v in [Vendor::Antigravity, Vendor::DeepSeek] {
                let f = shot.column(v);
                let (x0, x1) = (f.origin.x, f.origin.x + f.size.width);
                assert_eq!(
                    shot.canvas.area(x0, x1, 56.0, 105.0),
                    base.canvas.area(x0, x1, 56.0, 105.0),
                    "{v:?} text changed: {what}"
                );
            }
        }
        let low = [
            of(Vendor::Claude, plan(80, 80)),
            of(Vendor::Codex, plan(14, 14)),
        ];
        let shot = shoot(&low, &view(Disclosure::Collapsed, Some(focus)), theme);
        let red = over(theme.red(), 0.70, theme.well());
        assert_px(shot.gauge(Vendor::Codex, 49.0), red, 5.0, "dimmed red");
    });
}

// ---------------------------------------------------------------- dividers

#[test]
fn dividers_are_one_device_pixel_from_16_to_320() {
    everywhere(|theme| {
        let s = theme.scale as usize;
        let shot = shoot(&four(), &ALL, theme);
        let mut bottoms = vec![STRIP];
        for (part, f) in &shot.parts {
            if !matches!(part, Part::Column(_)) {
                bottoms.push(f.origin.y + f.size.height);
            }
        }
        assert_eq!(bottoms.len(), 6);
        for bottom in bottoms {
            let row = bottom as usize * s - 1;
            let at = |col, row| shot.canvas.pixel(col, row);
            let line = at(168 * s, row);
            let what = format!("divider above y={bottom} {theme:?}");
            assert!(diff(line, theme.bg()) > 8.0, "{what}: {line:?}");
            assert_px(at(16 * s, row), line, 2.0, &what);
            assert_px(at(320 * s - 1, row), line, 2.0, &what);
            assert_px(at(16 * s - 1, row), theme.bg(), 1.0, &what);
            assert_px(at(320 * s, row), theme.bg(), 1.0, &what);
            assert_px(at(168 * s, row - 1), theme.bg(), 1.0, &what);
            if row + 1 < shot.canvas.h {
                assert_px(at(168 * s, row + 1), theme.bg(), 1.0, &what);
            }
        }
    });
}

// ---------------------------------------------------------------- toggle

fn toggle_shot(disclosure: Disclosure, hovered: bool, theme: Theme) -> (Shot, f64) {
    let preview = Preview {
        disclosure,
        hovered: None,
        toggle_hovered: hovered,
    };
    let shot = shoot(&four(), &preview, theme);
    let top = shot.frame(Part::Toggle).origin.y;
    (shot, top)
}

#[test]
fn the_toggle_has_a_pill_only_when_hovered() {
    everywhere(|theme| {
        let (plain, top) = toggle_shot(Disclosure::Collapsed, false, theme);
        let (hot, _) = toggle_shot(Disclosure::Collapsed, true, theme);
        let (label, alpha) = if theme.dark {
            ([255.0; 3], 0.08)
        } else {
            ([0.0; 3], 0.06)
        };
        let pill = over(label, alpha, theme.bg());
        for (x, y) in [(9.0, 14.0), (200.0, 4.0), (200.0, 23.0), (327.0, 14.0)] {
            assert_px(hot.canvas.at(x, top + y), pill, 3.0, "pill");
            assert_px(plain.canvas.at(x, top + y), theme.bg(), 1.0, "no pill");
        }
        for (x, y, before) in plain.canvas.area(0.0, WIDTH, 0.0, plain.size.height) {
            if !inside((6.0, 330.0, top + 2.0, top + 26.0), x, y) {
                assert_eq!(hot.canvas.at(x, y), before, "outside at {x},{y} {theme:?}");
            }
        }
    });
}

/// How far down the chevron's ink sits, in the middle minus at the sides.
/// Positive points down.
fn chevron_dip(shot: &Shot, top: f64, theme: Theme) -> f64 {
    let ink: Vec<(f64, f64, f64)> = shot
        .canvas
        .area(309.0, 319.0, top, top + 27.0)
        .into_iter()
        .map(|(x, y, p)| (x, y, diff(p, theme.bg())))
        .filter(|p| p.2 > 8.0)
        .collect();
    assert!(!ink.is_empty(), "no chevron {theme:?}");
    let mean = |keep: fn(f64) -> bool| {
        let chosen: Vec<_> = ink.iter().filter(|p| keep((p.0 - 314.0).abs())).collect();
        let weight: f64 = chosen.iter().map(|p| p.2).sum();
        assert!(weight > 0.0, "chevron is not centred at x = 314 {theme:?}");
        chosen.iter().map(|p| p.1 * p.2).sum::<f64>() / weight
    };
    mean(|dx| dx < 1.0) - mean(|dx| dx > 2.5)
}

#[test]
fn the_toggle_text_and_chevron_follow_the_state() {
    everywhere(|theme| {
        let (collapsed, top) = toggle_shot(Disclosure::Collapsed, false, theme);
        let (single, single_top) = toggle_shot(Disclosure::Single(Vendor::Claude), false, theme);
        let (all, all_top) = toggle_shot(Disclosure::All, false, theme);
        let part = |s: &Shot, top: f64, x0, x1| -> Vec<Px> {
            let area = s.canvas.area(x0, x1, top, top + 27.0);
            area.into_iter().map(|p| p.2).collect()
        };

        assert_eq!(
            part(&collapsed, top, 0.0, WIDTH),
            part(&single, single_top, 0.0, WIDTH),
            "Single shows the same row as Collapsed"
        );
        assert_ne!(
            part(&collapsed, top, 308.0, 320.0),
            part(&all, all_top, 308.0, 320.0),
            "chevron"
        );
        assert_ne!(
            part(&collapsed, top, 16.0, 120.0),
            part(&all, all_top, 16.0, 120.0),
            "text"
        );
        assert!(chevron_dip(&collapsed, top, theme) > 0.5, "down {theme:?}");
        assert!(chevron_dip(&all, all_top, theme) < -0.5, "up {theme:?}");

        for (shot, top) in [(&collapsed, top), (&all, all_top)] {
            let text = ink(shot, theme, 16.0, 120.0, top, top + 27.0);
            assert_neutral(&text, "toggle text");
            for (x0, x1) in [(0.0, 15.0), (200.0, 308.0), (320.0, WIDTH)] {
                for p in part(shot, top, x0, x1) {
                    assert_px(p, theme.bg(), 1.0, "blank part of the toggle row");
                }
            }
        }
    });
}
