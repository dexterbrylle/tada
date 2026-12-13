use std::time::SystemTime;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBezierPath, NSColor, NSImage, NSView};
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
        Quota::Balance { cents, available } if model::is_low_balance(*cents, *available) => {
            Slot::Ring
        }
        Quota::Balance { .. } => Slot::Dot,
        quota => model::vendor_value(quota).map_or(Slot::Stub, Slot::Bar),
    })
}

pub fn slots(rows: &[Row], now: SystemTime) -> Vec<Slot> {
    let visible: Vec<_> = Vendor::ALL
        .iter()
        .filter_map(|vendor| rows.iter().find(|row| row.vendor == *vendor))
        .filter_map(|row| slot(row, now))
        .collect();
    if visible.is_empty() {
        vec![Slot::Bar(0); 4]
    } else {
        visible
    }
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

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Layout]
    struct IconView;

    impl IconView {
        #[unsafe(method(allowsVibrancy))]
        fn allows_vibrancy(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            for shape in &self.ivars().shapes {
                let inset = shape.stroke / 2.0;
                let rect = NSRect::new(
                    NSPoint::new(shape.x + inset, shape.y + inset),
                    NSSize::new(shape.w - shape.stroke, shape.h - shape.stroke),
                );
                let path = match shape.kind {
                    ShapeKind::Dot | ShapeKind::Ring => NSBezierPath::bezierPathWithOvalInRect(rect),
                    _ => NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                        rect, shape.radius, shape.radius,
                    ),
                };
                NSColor::blackColor().colorWithAlphaComponent(shape.alpha).set();
                if shape.stroke > 0.0 {
                    path.setLineWidth(shape.stroke);
                    path.stroke();
                } else {
                    path.fill();
                }
            }
        }
    }
);

pub fn image(slots: &[Slot]) -> Retained<NSImage> {
    let mtm = MainThreadMarker::new().expect("icon image requires the AppKit main thread");
    let layout = layout(slots);
    let size = NSSize::new(layout.width, layout.height);
    let bounds = NSRect::new(NSPoint::ZERO, size);
    let view: Retained<IconView> =
        unsafe { msg_send![super(IconView::alloc(mtm).set_ivars(layout)), initWithFrame: bounds] };
    let draw = RcBlock::new(move |dirty| {
        view.drawRect(dirty);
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
