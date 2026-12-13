mod common;

use ai_quota::icon::*;
use ai_quota::model::*;
use common::*;

const NOW: i64 = 1_797_170_400;

fn of(rows: &[Row]) -> Vec<Slot> {
    slots(rows, at(NOW))
}

#[test]
fn slots_follow_the_rows() {
    let rows = [
        row(Vendor::Claude, percent(97), NOW),
        row(Vendor::Codex, percent(0), NOW),
        unread(Vendor::Antigravity),
        row(Vendor::DeepSeek, balance(301, true), NOW),
    ];
    assert_eq!(of(&rows), [Slot::Bar(97), Slot::Bar(0), Slot::Stub, Slot::Dot]);
}

#[test]
fn deepseek_dot_or_ring() {
    let one = |c, a| of(&[row(Vendor::DeepSeek, balance(c, a), NOW)]);
    assert_eq!(one(100, true), [Slot::Dot]);
    assert_eq!(one(99, true), [Slot::Ring]);
    assert_eq!(one(5000, false), [Slot::Ring]);
}

#[test]
fn stale_after_60_minutes() {
    let claude = |age| of(&[row(Vendor::Claude, percent(50), NOW - age)]);
    assert_eq!(claude(3600), [Slot::Bar(50)]);
    assert_eq!(claude(3601), [Slot::Stub]);
    assert_eq!(of(&[row(Vendor::DeepSeek, balance(301, true), NOW - 3601)]), [Slot::Stub]);
}

#[test]
fn a_failed_refresh_keeps_a_fresh_bar() {
    let mut r = row(Vendor::Claude, percent(50), NOW);
    r.error = Some(ProbeError::Failed("x".into()));
    assert_eq!(of(&[r]), [Slot::Bar(50)]);
}

#[test]
fn no_plan_limits_is_left_out() {
    let api = row(Vendor::Claude, Quota::NoPlanLimits, NOW);
    assert_eq!(
        of(&[api.clone(), row(Vendor::Codex, percent(5), NOW)]),
        [Slot::Bar(5)]
    );
    assert_eq!(of(&[api]), [Slot::Bar(0); 4]);
    assert_eq!(of(&[]), [Slot::Bar(0); 4]);
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// The one shape of this kind at this x.
fn shape(l: &Layout, kind: ShapeKind, x: f64) -> Shape {
    let found: Vec<_> = l
        .shapes
        .iter()
        .filter(|s| s.kind == kind && close(s.x, x))
        .collect();
    assert_eq!(found.len(), 1, "{kind:?} at {x} in {:?}", l.shapes);
    *found[0]
}

#[track_caller]
fn assert_box(s: Shape, y: f64, w: f64, h: f64, alpha: f64, stroke: f64) {
    assert!(
        close(s.y, y)
            && close(s.w, w)
            && close(s.h, h)
            && close(s.alpha, alpha)
            && close(s.stroke, stroke),
        "{s:?}"
    );
}

fn size(l: &Layout, width: f64, shapes: usize) {
    assert!(close(l.width, width), "width {}", l.width);
    assert!(close(l.height, 14.0), "height {}", l.height);
    assert_eq!(l.shapes.len(), shapes, "{:?}", l.shapes);
}

#[test]
fn empty_icon_is_four_tracks_18_wide() {
    let l = layout(&[Slot::Bar(0); 4]);
    size(&l, 18.0, 4);
    for x in [0.0, 5.0, 10.0, 15.0] {
        let t = shape(&l, ShapeKind::Track, x);
        assert_box(t, 0.0, 3.0, 14.0, 0.3, 0.0);
        assert!(close(t.radius, 1.0));
    }
}

#[test]
fn fill_height_rounds_to_half_points_with_a_minimum() {
    for (pct, h) in [
        (1, 2.0),
        (14, 2.0),
        (15, 2.0),
        (18, 2.5),
        (50, 7.0),
        (97, 13.5),
        (99, 14.0),
        (100, 14.0),
    ] {
        let l = layout(&[Slot::Bar(pct)]);
        size(&l, 3.0, 2);
        assert_box(shape(&l, ShapeKind::Track, 0.0), 0.0, 3.0, 14.0, 0.3, 0.0);
        let fill = shape(&l, ShapeKind::Fill, 0.0);
        assert_box(fill, 0.0, 3.0, h, 1.0, 0.0);
        assert!(close(fill.radius, 1.0));
    }
}

#[test]
fn stub_dot_and_ring() {
    let l = layout(&[Slot::Stub]);
    size(&l, 3.0, 1);
    let s = shape(&l, ShapeKind::Stub, 0.0);
    assert_box(s, 0.0, 3.0, 3.0, 1.0, 0.0);
    assert!(close(s.radius, 1.0));

    let l = layout(&[Slot::Dot]);
    size(&l, 5.0, 1);
    assert_box(shape(&l, ShapeKind::Dot, 0.0), 4.5, 5.0, 5.0, 1.0, 0.0);

    let l = layout(&[Slot::Ring]);
    size(&l, 5.0, 1);
    assert_box(shape(&l, ShapeKind::Ring, 0.0), 4.5, 5.0, 5.0, 1.0, 1.25);
}

#[test]
fn items_are_2pt_apart() {
    let l = layout(&[Slot::Dot, Slot::Bar(100), Slot::Ring, Slot::Stub]);
    size(&l, 22.0, 5);
    shape(&l, ShapeKind::Dot, 0.0);
    shape(&l, ShapeKind::Track, 7.0);
    shape(&l, ShapeKind::Fill, 7.0);
    shape(&l, ShapeKind::Ring, 12.0);
    shape(&l, ShapeKind::Stub, 19.0);
}

#[test]
fn image_is_a_template_of_the_layout_size() {
    for s in [&[Slot::Bar(0); 4][..], &[Slot::Bar(50), Slot::Stub, Slot::Dot]] {
        let img = image(s);
        assert!(img.isTemplate());
        let want = layout(s);
        assert!(close(img.size().width, want.width));
        assert!(close(img.size().height, want.height));
    }
}
