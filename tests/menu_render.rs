//! Draws `menu::preview` into sRGB bitmaps and checks pixels. Points are
//! measured from the top left, like `preview_layout`.
mod common;

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

use ai_quota::menu::{self, gauge_columns, gauge_fill_height, Part, Preview};
use ai_quota::model::{Disclosure, Label, Pool, ProbeError, Quota, Reset, Row, Vendor, Window};
use block2::RcBlock;
use common::*;
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::{autoreleasepool, Retained};
use objc2::{msg_send, ClassType};
use objc2_app_kit::{
    NSAffineTransformNSAppKitAdditions, NSAppearance, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSColor, NSCompositingOperation, NSGraphicsContext, NSImageCacheMode,
    NSRectFillUsingOperation,
};
use objc2_foundation::{NSAffineTransform, NSPoint, NSRect, NSSize};

const NOW: i64 = 1_797_170_400;
const WIDTH: f64 = 336.0;
const STRIP: f64 = 116.0;
const TOGGLE: f64 = 28.0;

// ---------------------------------------------------------------- bitmap

// An NSBitmapImageRep cannot be tagged sRGB without the NSColorSpace feature,
// so the bitmap is a CoreGraphics one.
#[repr(C)]
struct CGContext([u8; 0]);

unsafe impl RefEncode for CGContext {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGContext", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *const c_void;
    fn CGColorSpaceRelease(space: *const c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *const c_void,
        bitmap_info: u32,
    ) -> *mut CGContext;
    fn CGContextRelease(context: *mut CGContext);
}

type Px = [f64; 3];

struct Canvas {
    data: Vec<u8>,
    w: usize,
    h: usize,
    scale: f64,
}

impl Canvas {
    /// A `size` point canvas, transparent or filled with `background`.
    /// `draw` uses AppKit's bottom-left coordinates.
    fn new(size: NSSize, scale: f64, background: Option<u8>, draw: impl FnOnce()) -> Self {
        let w = (size.width * scale).ceil() as usize;
        let h = (size.height * scale).ceil() as usize;
        let mut data = vec![0u8; w * h * 4];
        // One drawing at a time: tests drawing in parallel now and then got
        // stray pixels in each other's bitmaps.
        static DRAWING: Mutex<()> = Mutex::new(());
        let _alone = DRAWING.lock().unwrap_or_else(|e| e.into_inner());
        // The pool makes the context die here, before `data` can be freed.
        autoreleasepool(|_| unsafe {
            let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            // 1 = premultiplied alpha last: the bytes are R, G, B, A.
            let cg = CGBitmapContextCreate(data.as_mut_ptr().cast(), w, h, 8, w * 4, space, 1);
            let cg = NonNull::new(cg).expect("bitmap context").as_ptr();
            let context: Retained<NSGraphicsContext> = msg_send![
                NSGraphicsContext::class(),
                graphicsContextWithCGContext: cg,
                flipped: false
            ];
            NSGraphicsContext::saveGraphicsState_class();
            NSGraphicsContext::setCurrentContext(Some(&context));
            let transform = NSAffineTransform::transform();
            transform.scaleBy(scale);
            transform.concat();
            if let Some(v) = background {
                srgb([v; 3], 1.0).setFill();
                NSRectFillUsingOperation(
                    NSRect::new(NSPoint::ZERO, size),
                    NSCompositingOperation::Copy,
                );
            }
            draw();
            context.flushGraphics();
            NSGraphicsContext::restoreGraphicsState_class();
            drop(context);
            CGContextRelease(cg);
            CGColorSpaceRelease(space);
        });
        Canvas { data, w, h, scale }
    }

    /// A device pixel; row 0 is the top row.
    fn pixel(&self, col: usize, row: usize) -> Px {
        assert!(col < self.w && row < self.h, "pixel {col},{row} outside");
        let i = (row * self.w + col) * 4;
        [0, 1, 2].map(|c| f64::from(self.data[i + c]))
    }

    fn device(&self, v: f64) -> usize {
        (v * self.scale) as usize
    }

    /// The pixel that contains the point.
    fn at(&self, x: f64, y: f64) -> Px {
        self.pixel(self.device(x), self.device(y))
    }

    fn alpha_at(&self, x: f64, y: f64) -> u8 {
        self.data[(self.device(y) * self.w + self.device(x)) * 4 + 3]
    }

    /// Every device pixel whose centre lies in the area, with that centre in points.
    fn area(&self, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<(f64, f64, Px)> {
        let mut out = Vec::new();
        for row in 0..self.h {
            let y = (row as f64 + 0.5) / self.scale;
            if y < y0 || y >= y1 {
                continue;
            }
            for col in 0..self.w {
                let x = (col as f64 + 0.5) / self.scale;
                if x >= x0 && x < x1 {
                    out.push((x, y, self.pixel(col, row)));
                }
            }
        }
        out
    }
}

fn srgb(c: [u8; 3], alpha: f64) -> Retained<NSColor> {
    let [r, g, b] = c.map(|v| f64::from(v) / 255.0);
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}

// ---------------------------------------------------------------- colours

fn hex(v: u32) -> Px {
    [(v >> 16) & 255, (v >> 8) & 255, v & 255].map(f64::from)
}

fn over(top: Px, alpha: f64, under: Px) -> Px {
    [0, 1, 2].map(|c| top[c] * alpha + under[c] * (1.0 - alpha))
}

/// Largest channel difference.
fn diff(a: Px, b: Px) -> f64 {
    (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f64::max)
}

fn chroma(p: Px) -> f64 {
    p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])
}

fn reddish(p: Px) -> bool {
    p[0] > p[1] + 40.0 && p[0] > p[2] + 40.0
}

#[track_caller]
fn assert_px(got: Px, want: Px, tolerance: f64, what: &str) {
    assert!(
        diff(got, want) <= tolerance,
        "{what}: got {got:?}, want {want:?} +/- {tolerance}"
    );
}

#[derive(Clone, Copy, Debug)]
struct Theme {
    dark: bool,
    scale: f64,
}

impl Theme {
    fn pick(self, dark: u32, light: u32) -> Px {
        hex(if self.dark { dark } else { light })
    }

    fn background(self) -> u8 {
        if self.dark {
            30
        } else {
            245
        }
    }

    fn bg(self) -> Px {
        [f64::from(self.background()); 3]
    }

    fn vendor(self, v: Vendor) -> Px {
        match v {
            Vendor::Claude => self.pick(0xE87D5A, 0xD46643),
            Vendor::Codex => self.pick(0x34C78A, 0x1FA971),
            Vendor::Antigravity => self.pick(0x7A7EFF, 0x6366F1),
            Vendor::OpenCode => self.pick(0xF2B84B, 0xC98A1A),
            Vendor::Omp => self.pick(0x38C8D4, 0x169AA6),
            Vendor::Kimi => self.pick(0xC07BFF, 0x9A52E8),
            Vendor::DeepSeek => self.pick(0x4D89FF, 0x346EEB),
            Vendor::Moonshot => self.pick(0xE66BA8, 0xCC4B8C),
        }
    }

    fn capsule(self, boosted: bool) -> (f64, f64) {
        match (self.dark, boosted) {
            (true, false) => (0.08, 0.16),
            (false, false) => (0.06, 0.14),
            (true, true) => (0.11, 0.24),
            (false, true) => (0.09, 0.24),
        }
    }

    /// A semantic colour as this appearance composites it on the background.
    fn swatch(self, color: fn() -> Retained<NSColor>) -> Px {
        let size = NSSize::new(8.0, 8.0);
        let mut out = [0.0; 3];
        in_appearance(self.dark, || {
            let canvas = Canvas::new(size, 1.0, Some(self.background()), || {
                color().setFill();
                NSRectFillUsingOperation(
                    NSRect::new(NSPoint::ZERO, size),
                    NSCompositingOperation::SourceOver,
                );
            });
            out = canvas.pixel(4, 4);
        });
        out
    }

    fn well(self) -> Px {
        self.swatch(NSColor::quaternaryLabelColor)
    }

    fn red(self) -> Px {
        self.swatch(NSColor::systemRedColor)
    }
}

fn in_appearance(dark: bool, f: impl FnOnce()) {
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    let appearance = NSAppearance::appearanceNamed(name).expect("appearance");
    let f = Cell::new(Some(f));
    let block = RcBlock::new(|| (f.take().expect("drawn once"))());
    appearance.performAsCurrentDrawingAppearance(&block);
}

/// Runs `test` in dark and light at 1x and 2x.
fn everywhere(test: impl Fn(Theme)) {
    for dark in [true, false] {
        for scale in [1.0, 2.0] {
            autoreleasepool(|_| test(Theme { dark, scale }));
        }
    }
}

// ---------------------------------------------------------------- scene

fn view(disclosure: Disclosure, hovered: Option<Vendor>) -> Preview {
    Preview {
        disclosure,
        hovered,
        toggle_hovered: false,
    }
}

const ALL: Preview = Preview {
    disclosure: Disclosure::All,
    hovered: None,
    toggle_hovered: false,
};

struct Shot {
    canvas: Canvas,
    size: NSSize,
    parts: Vec<(Part, NSRect)>,
}

impl Shot {
    fn frame(&self, part: Part) -> NSRect {
        let found: Vec<_> = self.parts.iter().filter(|(p, _)| *p == part).collect();
        assert_eq!(found.len(), 1, "{part:?} in {:?}", self.parts);
        found[0].1
    }

    fn column(&self, v: Vendor) -> NSRect {
        self.frame(Part::Column(v))
    }

    /// The centre line of a vendor's gauge.
    fn cx(&self, v: Vendor) -> f64 {
        let f = self.column(v);
        f.origin.x + f.size.width / 2.0
    }

    /// The gauge graphic at a height, on the column's centre line.
    fn gauge(&self, v: Vendor, y: f64) -> Px {
        self.canvas.at(self.cx(v), y)
    }

    /// The vertical centres of the meters of a detail row, top first. At
    /// x = 170 only meters are taller than a few points (there is no error
    /// line or credit note in the rows this is used on).
    fn meters(&self, v: Vendor, theme: Theme) -> Vec<f64> {
        let f = self.frame(Part::Detail(v));
        let col = self.canvas.device(170.0);
        let top = self.canvas.device(f.origin.y);
        let bottom = self.canvas.device(f.origin.y + f.size.height);
        let mut out = Vec::new();
        let mut start = None;
        for row in top..=bottom {
            let inked = row < bottom && diff(self.canvas.pixel(col, row), theme.bg()) > 4.0;
            match (inked, start) {
                (true, None) => start = Some(row),
                (false, Some(first)) => {
                    if (row - first) as f64 >= 4.0 * theme.scale {
                        out.push((first + row) as f64 / 2.0 / theme.scale);
                    }
                    start = None;
                }
                _ => {}
            }
        }
        out
    }
}

fn shoot(rows: &[Row], preview: &Preview, theme: Theme) -> Shot {
    let (size, parts) = menu::preview_layout(rows, at(NOW), preview);
    // Created outside the appearance: colours must resolve at draw time.
    let image = menu::preview(rows, at(NOW), preview);
    assert_eq!(image.size(), size, "image and layout sizes differ");
    image.setCacheMode(NSImageCacheMode::Never);
    let mut canvas = None;
    in_appearance(theme.dark, || {
        canvas = Some(Canvas::new(
            size,
            theme.scale,
            Some(theme.background()),
            || image.drawInRect(NSRect::new(NSPoint::ZERO, size)),
        ));
    });
    Shot {
        canvas: canvas.unwrap(),
        size,
        parts,
    }
}

fn win(label: Label, pct: u8) -> Window {
    window(label, pct, Reset::At(NOW + 3600), true)
}

/// One pool with a 5-hour and a weekly window.
fn plan(pct: u8, weekly: u8) -> Quota {
    pools(vec![pool(vec![
        win(Label::FiveHour, pct),
        win(Label::Week, weekly),
    ])])
}

/// Antigravity's pools, each with one window.
fn agy(named: &[(Option<&str>, u8)]) -> Quota {
    pools(
        named
            .iter()
            .map(|(name, pct)| Pool {
                name: name.map(str::to_owned),
                windows: vec![win(Label::FiveHour, *pct)],
            })
            .collect(),
    )
}

fn of(vendor: Vendor, quota: Quota) -> Row {
    row(vendor, quota, NOW)
}

fn failed(mut r: Row) -> Row {
    r.error = Some(ProbeError::Failed("example".into()));
    r
}

fn four() -> Vec<Row> {
    vec![
        of(Vendor::Claude, plan(80, 90)),
        of(Vendor::Codex, plan(100, 90)),
        of(
            Vendor::Antigravity,
            agy(&[(Some("Gemini"), 100), (Some("Claude and GPT"), 100)]),
        ),
        of(Vendor::DeepSeek, balance(301, true)),
    ]
}

/// A fill over the well on the plain background.
fn filled(theme: Theme, colour: Px, alpha: f64) -> Px {
    over(colour, alpha, theme.well())
}

/// The gradient's colour at `t`, from `(location, dark, light)` stops.
fn stops(theme: Theme, list: &[(f64, u32, u32)], t: f64) -> Px {
    let next = list
        .iter()
        .position(|s| s.0 >= t)
        .unwrap_or(list.len() - 1)
        .max(1);
    let (a, b) = (list[next - 1], list[next]);
    let f = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    over(theme.pick(b.1, b.2), f, theme.pick(a.1, a.2))
}

const THREE: [(f64, u32, u32); 3] = [
    (0.0, 0x4F8CFF, 0x3B78E7),
    (0.52, 0x8E75FF, 0x7B61FF),
    (1.0, 0xD96570, 0xC85260),
];
const GEMINI: [(f64, u32, u32); 2] = [(0.0, 0x4F8CFF, 0x3B78E7), (1.0, 0x8E75FF, 0x7B61FF)];
const OTHER_POOL: [(f64, u32, u32); 2] = [(0.0, 0x8E75FF, 0x7B61FF), (1.0, 0xE87D5A, 0xD46643)];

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

// ---------------------------------------------------------------- layout

fn layout(rows: &[Row], preview: &Preview) -> (NSSize, Vec<(Part, NSRect)>) {
    menu::preview_layout(rows, at(NOW), preview)
}

fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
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

/// The strongest ink in an area: the pixels furthest from the background,
/// strongest first.
fn ink(shot: &Shot, theme: Theme, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<Px> {
    let mut area: Vec<Px> = shot
        .canvas
        .area(x0, x1, y0, y1)
        .into_iter()
        .map(|p| p.2)
        .collect();
    area.sort_by(|a, b| diff(*b, theme.bg()).total_cmp(&diff(*a, theme.bg())));
    let most = diff(area[0], theme.bg());
    assert!(most > 30.0, "no text in {x0}..{x1} x {y0}..{y1} {theme:?}");
    area.retain(|p| diff(*p, theme.bg()) > most * 0.8);
    area
}

/// The number under a gauge.
fn gauge_number(shot: &Shot, theme: Theme, v: Vendor) -> Vec<Px> {
    let f = shot.column(v);
    let (x0, x1) = (f.origin.x + 4.0, f.origin.x + f.size.width - 4.0);
    ink(shot, theme, x0, x1, 58.0, 74.0)
}

/// The balance on the right of the DeepSeek detail row.
fn balance_readout(shot: &Shot, theme: Theme) -> Vec<Px> {
    let f = shot.frame(Part::Detail(Vendor::DeepSeek));
    let y1 = f.origin.y + f.size.height - 2.0;
    ink(shot, theme, 200.0, 320.0, f.origin.y, y1)
}

#[track_caller]
fn assert_neutral(pixels: &[Px], what: &str) {
    for p in pixels {
        assert!(chroma(*p) <= 14.0, "{what} has a hue: {p:?}");
    }
}

#[track_caller]
fn assert_red_text(pixels: &[Px], what: &str) {
    assert!(
        pixels.iter().all(|p| reddish(*p)),
        "{what} not red: {pixels:?}"
    );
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

// ---------------------------------------------------------------- hover and focus

/// The accent capsule of a part, as (x0, x1, y0, y1).
fn capsule_of(part: Part, f: NSRect) -> (f64, f64, f64, f64) {
    let (y0, y1) = (f.origin.y + 3.0, f.origin.y + f.size.height - 3.0);
    match part {
        Part::Column(_) => (f.origin.x + 3.0, f.origin.x + f.size.width - 3.0, y0, y1),
        _ => (6.0, 330.0, y0, y1),
    }
}

fn inside((x0, x1, y0, y1): (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= x0 && x < x1 && y >= y0 && y < y1
}

/// A point of a column's capsule with nothing drawn over it.
fn column_point(shot: &Shot, v: Vendor) -> Px {
    shot.canvas.at(shot.column(v).origin.x + 6.0, 40.0)
}

/// A point of a detail capsule with nothing drawn over it.
fn detail_point(shot: &Shot, v: Vendor) -> Px {
    let f = shot.frame(Part::Detail(v));
    shot.canvas.at(10.0, f.origin.y + f.size.height / 2.0)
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
