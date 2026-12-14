use std::time::SystemTime;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSBezierPath, NSColor, NSImage};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::model::{self, Quota, Row, Vendor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Bar(u8),
    Stub,
    Dot,
    Ring,
}

pub(crate) fn slot(row: &Row, now: SystemTime) -> Option<Slot> {
    let Some(reading) = &row.last_good else {
        return Some(Slot::Stub);
    };
    if reading.quota == Quota::NoPlanLimits {
        return None;
    }
    if model::is_stale(reading.read_at, now) {
        return Some(Slot::Stub);
    }
    Some(match &reading.quota {
        Quota::Credits(c) if c.limit_cents.is_none() => {
            if model::is_low_credits(c) {
                Slot::Ring
            } else {
                Slot::Dot
            }
        }
        quota => model::vendor_value(quota).map_or(Slot::Stub, Slot::Bar),
    })
}

/// Whether a row is bar-like and whether it is a credit row. A capped credit
/// is both; a reading alone decides, so a stale one still classifies its row.
fn kinds(row: &Row) -> (bool, bool) {
    let Some(reading) = &row.last_good else {
        let prepaid = row.vendor.is_prepaid();
        return (!prepaid, prepaid);
    };
    match &reading.quota {
        Quota::Pools { .. } => (true, false),
        Quota::Credits(c) => (c.limit_cents.is_some(), true),
        Quota::NoPlanLimits => (false, false),
    }
}

/// The one aggregate slot for five or more vendors.
fn credit_slot(rows: &[&Row], now: SystemTime) -> Slot {
    let fresh: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let reading = row.last_good.as_ref()?;
            if model::is_stale(reading.read_at, now) {
                return None;
            }
            match &reading.quota {
                Quota::Credits(c) => Some(c),
                _ => None,
            }
        })
        .collect();
    if fresh.is_empty() {
        Slot::Stub
    } else if fresh
        .iter()
        .any(|c| model::is_low_credits(c) || c.remaining_cents == 0)
    {
        Slot::Ring
    } else {
        Slot::Dot
    }
}

pub fn slots(rows: &[Row], now: SystemTime) -> Vec<Slot> {
    let visible: Vec<(&Row, Slot)> = Vendor::ALL
        .iter()
        .filter_map(|vendor| rows.iter().find(|row| row.vendor == *vendor))
        .filter_map(|row| slot(row, now).map(|slot| (row, slot)))
        .collect();
    if visible.len() <= 4 {
        return if visible.is_empty() {
            vec![Slot::Bar(0); 4]
        } else {
            visible.into_iter().map(|(_, slot)| slot).collect()
        };
    }
    let bars: Vec<Slot> = visible
        .iter()
        .filter(|(row, _)| kinds(row).0)
        .map(|(_, slot)| *slot)
        .collect();
    let credits: Vec<&Row> = visible
        .iter()
        .filter(|(row, _)| kinds(row).1)
        .map(|(row, _)| *row)
        .collect();
    let mut slots: Vec<Slot> = bars.iter().take(3).copied().collect();
    slots.push(if credits.is_empty() {
        bars.iter()
            .skip(3)
            .filter_map(|slot| match slot {
                Slot::Bar(pct) => Some(*pct),
                _ => None,
            })
            .min()
            .map_or(Slot::Stub, Slot::Bar)
    } else {
        credit_slot(&credits, now)
    });
    slots
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Track,
    Fill,
    Stub,
    Dot,
    Ring,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub alpha: f64,
    pub stroke: f64,
}

pub struct Layout {
    pub width: f64,
    pub height: f64,
    pub shapes: Vec<Shape>,
}

pub fn layout(slots: &[Slot]) -> Layout {
    let mut x = 0.0;
    let mut shapes = Vec::with_capacity(slots.len() * 2);
    for slot in slots {
        let w = match slot {
            Slot::Bar(_) | Slot::Stub => 3.0,
            Slot::Dot | Slot::Ring => 5.0,
        };
        let mut push = |kind, y, h, radius, alpha, stroke| {
            shapes.push(Shape {
                kind,
                x,
                y,
                w,
                h,
                radius,
                alpha,
                stroke,
            });
        };
        match *slot {
            Slot::Bar(pct) => {
                push(ShapeKind::Track, 0.0, 14.0, 1.0, 0.3, 0.0);
                if pct > 0 {
                    let fill = (f64::from(pct.min(100)) * 0.28).round() / 2.0;
                    push(ShapeKind::Fill, 0.0, fill.max(2.0), 1.0, 1.0, 0.0);
                }
            }
            Slot::Stub => push(ShapeKind::Stub, 0.0, 3.0, 1.0, 1.0, 0.0),
            Slot::Dot => push(ShapeKind::Dot, 4.5, 5.0, 2.5, 1.0, 0.0),
            Slot::Ring => push(ShapeKind::Ring, 4.5, 5.0, 2.5, 1.0, 1.25),
        }
        x += w + 2.0;
    }
    Layout {
        width: (x - 2.0_f64).max(0.0),
        height: 14.0,
        shapes,
    }
}

pub fn image(slots: &[Slot]) -> Retained<NSImage> {
    let layout = layout(slots);
    let size = NSSize::new(layout.width, layout.height);
    let draw = RcBlock::new(move |_: NSRect| {
        for shape in &layout.shapes {
            let inset = shape.stroke / 2.0;
            let rect = NSRect::new(
                NSPoint::new(shape.x + inset, shape.y + inset),
                NSSize::new(shape.w - shape.stroke, shape.h - shape.stroke),
            );
            let path = match shape.kind {
                ShapeKind::Dot | ShapeKind::Ring => NSBezierPath::bezierPathWithOvalInRect(rect),
                _ => NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    rect,
                    shape.radius,
                    shape.radius,
                ),
            };
            NSColor::blackColor()
                .colorWithAlphaComponent(shape.alpha)
                .set();
            if shape.stroke > 0.0 {
                path.setLineWidth(shape.stroke);
                path.stroke();
            } else {
                path.fill();
            }
        }
        true.into()
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, false, &draw);
    image.setTemplate(true);
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_image_can_be_created_off_the_main_thread() {
        std::thread::spawn(|| {
            objc2::rc::autoreleasepool(|_| {
                let image = image(&[Slot::Bar(80), Slot::Ring]);
                assert!(image.isTemplate());
                assert_eq!(image.size(), NSSize::new(10.0, 14.0));
            });
        })
        .join()
        .unwrap();
    }

    #[test]
    fn icon_empty_dashboard_and_api_key_exclusion() {
        let now = SystemTime::UNIX_EPOCH;
        assert_eq!(slots(&[], now), [Slot::Bar(0); 4]);
        let unread = Row {
            vendor: Vendor::DeepSeek,
            last_good: None,
            error: None,
        };
        let api_key = Row {
            vendor: Vendor::Claude,
            last_good: Some(model::Reading {
                quota: Quota::NoPlanLimits,
                read_at: now,
            }),
            error: None,
        };
        assert_eq!(slots(&[unread, api_key], now), [Slot::Stub]);
    }

    fn at(secs: i64) -> SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64)
    }

    const NOW: i64 = 1_797_170_400;

    fn plan(vendor: Vendor, pct: u8) -> Row {
        Row {
            vendor,
            last_good: Some(model::Reading {
                quota: Quota::Pools {
                    pools: vec![model::Pool {
                        name: None,
                        windows: vec![model::Window {
                            label: model::Label::FiveHour,
                            left_pct: pct,
                            resets: model::Reset::Unknown,
                            in_icon: true,
                        }],
                    }],
                    reset_credit: None,
                    extra_credits: None,
                },
                read_at: at(NOW),
            }),
            error: None,
        }
    }

    fn credit(vendor: Vendor, cents: u32, limit: Option<u32>, age: i64) -> Row {
        Row {
            vendor,
            last_good: Some(model::Reading {
                quota: Quota::Credits(model::Credits {
                    limit_cents: limit,
                    ..model::Credits::prepaid_usd(cents, true)
                }),
                read_at: at(NOW - age),
            }),
            error: None,
        }
    }

    fn unread(vendor: Vendor) -> Row {
        Row {
            vendor,
            last_good: None,
            error: None,
        }
    }

    fn multi_five_rows() -> Vec<Row> {
        vec![
            plan(Vendor::Claude, 80),
            plan(Vendor::Codex, 90),
            plan(Vendor::Antigravity, 70),
            plan(Vendor::OpenCode, 60),
            credit(Vendor::DeepSeek, 1200, None, 0),
        ]
    }

    #[test]
    fn multi_one_to_four_vendors_keep_one_slot_each() {
        let rows = [
            plan(Vendor::Claude, 97),
            plan(Vendor::Codex, 0),
            credit(Vendor::OpenCode, 3150, Some(5000), 0),
            credit(Vendor::DeepSeek, 301, None, 0),
        ];
        assert_eq!(slots(&rows[..1], at(NOW)), [Slot::Bar(97)]);
        assert_eq!(slots(&rows[..2], at(NOW)), [Slot::Bar(97), Slot::Bar(0)]);
        assert_eq!(
            slots(&rows[..3], at(NOW)),
            [Slot::Bar(97), Slot::Bar(0), Slot::Bar(63)]
        );
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(97), Slot::Bar(0), Slot::Bar(63), Slot::Dot]
        );
    }

    #[test]
    fn multi_five_vendors_are_three_bars_and_one_aggregate() {
        let healthy = multi_five_rows();
        assert_eq!(
            slots(&healthy, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Dot]
        );
        let mut low = healthy;
        low.push(credit(Vendor::Moonshot, 99, None, 0));
        assert_eq!(
            slots(&low, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Ring]
        );
    }

    #[test]
    fn multi_a_stale_or_unread_credit_never_turns_the_aggregate_into_a_ring() {
        let mut rows = multi_five_rows();
        rows[4] = credit(Vendor::DeepSeek, 1200, None, 3601);
        rows.push(unread(Vendor::Moonshot));
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Stub]
        );
        rows[4] = credit(Vendor::DeepSeek, 50, None, 3601);
        rows[5] = credit(Vendor::Moonshot, 1200, None, 0);
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Dot]
        );
    }

    #[test]
    fn multi_a_capped_credit_is_a_bar_and_counts_in_the_aggregate() {
        let rows = [
            plan(Vendor::Claude, 80),
            plan(Vendor::Codex, 90),
            credit(Vendor::OpenCode, 3150, Some(5000), 0),
            credit(Vendor::DeepSeek, 1200, None, 0),
            credit(Vendor::Moonshot, 1300, None, 0),
        ];
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(63), Slot::Dot]
        );
        let mut used_up = rows;
        used_up[2] = credit(Vendor::OpenCode, 0, Some(5000), 0);
        assert_eq!(
            slots(&used_up, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(0), Slot::Ring]
        );
    }

    #[test]
    fn multi_fewer_than_three_bars_still_ends_with_the_aggregate() {
        let rows = [
            plan(Vendor::Claude, 80),
            plan(Vendor::Codex, 90),
            credit(Vendor::OpenCode, 500, None, 0),
            credit(Vendor::DeepSeek, 1200, None, 0),
            credit(Vendor::Moonshot, 1300, None, 0),
        ];
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Dot]
        );
    }

    #[test]
    fn multi_plan_overflow_shows_the_lowest_bar_or_a_stub() {
        let pcts = [80u8, 90, 70, 60, 50, 40, 30, 20];
        let rows: Vec<Row> = Vendor::ALL
            .iter()
            .zip(pcts)
            .map(|(vendor, pct)| plan(*vendor, pct))
            .collect();
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Bar(20)]
        );
        let stale: Vec<Row> = rows
            .iter()
            .map(|row| Row {
                last_good: row.last_good.as_ref().map(|reading| model::Reading {
                    read_at: at(NOW - 3601),
                    ..reading.clone()
                }),
                ..row.clone()
            })
            .collect();
        assert_eq!(
            slots(&stale, at(NOW)),
            [Slot::Stub, Slot::Stub, Slot::Stub, Slot::Stub]
        );
    }

    #[test]
    fn multi_unread_prepaid_vendors_at_launch_are_a_stub() {
        let rows: Vec<Row> = Vendor::ALL.iter().map(|vendor| unread(*vendor)).collect();
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Stub, Slot::Stub, Slot::Stub, Slot::Stub]
        );
    }

    #[test]
    fn multi_an_unread_prepaid_vendor_is_a_credit_and_an_unread_plan_is_a_bar() {
        let mut rows = vec![
            plan(Vendor::Claude, 80),
            plan(Vendor::Codex, 90),
            plan(Vendor::Antigravity, 70),
            plan(Vendor::OpenCode, 60),
            unread(Vendor::Moonshot),
        ];
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Stub]
        );
        rows[4] = unread(Vendor::Kimi);
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Bar(70), Slot::Bar(60)]
        );
    }

    #[test]
    fn multi_no_plan_limits_rows_do_not_count_towards_five() {
        let rows = [
            plan(Vendor::Claude, 80),
            plan(Vendor::Codex, 90),
            Row {
                vendor: Vendor::Antigravity,
                last_good: Some(model::Reading {
                    quota: Quota::NoPlanLimits,
                    read_at: at(NOW),
                }),
                error: None,
            },
            credit(Vendor::DeepSeek, 1200, None, 0),
            credit(Vendor::Moonshot, 1300, None, 0),
        ];
        assert_eq!(
            slots(&rows, at(NOW)),
            [Slot::Bar(80), Slot::Bar(90), Slot::Dot, Slot::Dot]
        );
    }

    #[test]
    fn icon_layout_rounds_fills_and_keeps_the_ring_inside_its_box() {
        let result = layout(&[
            Slot::Bar(0),
            Slot::Bar(1),
            Slot::Bar(41),
            Slot::Stub,
            Slot::Ring,
        ]);
        assert_eq!((result.width, result.height), (25.0, 14.0));
        assert_eq!(
            result
                .shapes
                .iter()
                .map(|s| (s.kind, s.x, s.h))
                .collect::<Vec<_>>(),
            [
                (ShapeKind::Track, 0.0, 14.0),
                (ShapeKind::Track, 5.0, 14.0),
                (ShapeKind::Fill, 5.0, 2.0),
                (ShapeKind::Track, 10.0, 14.0),
                (ShapeKind::Fill, 10.0, 5.5),
                (ShapeKind::Stub, 15.0, 3.0),
                (ShapeKind::Ring, 20.0, 5.0),
            ]
        );
        assert_eq!(
            result.shapes.last().map(|s| (s.y, s.stroke)),
            Some((4.5, 1.25))
        );
    }
}
