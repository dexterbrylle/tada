//! The offscreen bitmap harness: draws `menu::preview` into an sRGB bitmap
//! and samples it. Shared by the menu render tests.
#![allow(dead_code)]

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

use ai_quota::menu::{self, Part, Preview};
use ai_quota::model::{Disclosure, Label, Pool, ProbeError, Quota, Reset, Row, Vendor, Window};
use block2::RcBlock;
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::{autoreleasepool, Retained};
use objc2::{msg_send, ClassType};
use objc2_app_kit::{
    NSAffineTransformNSAppKitAdditions, NSAppearance, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSColor, NSCompositingOperation, NSGraphicsContext,
    NSImageCacheMode, NSRectFillUsingOperation,
};
use objc2_foundation::{NSAffineTransform, NSPoint, NSRect, NSSize};

use super::*;

pub const NOW: i64 = 1_797_170_400;
pub const WIDTH: f64 = 336.0;
pub const STRIP: f64 = 116.0;
pub const TOGGLE: f64 = 28.0;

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

pub type Px = [f64; 3];

pub struct Canvas {
    data: Vec<u8>,
    w: usize,
    pub h: usize,
    pub scale: f64,
}

impl Canvas {
    /// A `size` point canvas, transparent or filled with `background`.
    /// `draw` uses AppKit's bottom-left coordinates.
    pub fn new(size: NSSize, scale: f64, background: Option<u8>, draw: impl FnOnce()) -> Self {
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
    pub fn pixel(&self, col: usize, row: usize) -> Px {
        assert!(col < self.w && row < self.h, "pixel {col},{row} outside");
        let i = (row * self.w + col) * 4;
        [0, 1, 2].map(|c| f64::from(self.data[i + c]))
    }

    pub fn device(&self, v: f64) -> usize {
        (v * self.scale) as usize
    }

    /// The pixel that contains the point.
    pub fn at(&self, x: f64, y: f64) -> Px {
        self.pixel(self.device(x), self.device(y))
    }

    pub fn alpha_at(&self, x: f64, y: f64) -> u8 {
        self.data[(self.device(y) * self.w + self.device(x)) * 4 + 3]
    }

    /// Every device pixel whose centre lies in the area, with that centre in points.
    pub fn area(&self, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<(f64, f64, Px)> {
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

pub fn srgb(c: [u8; 3], alpha: f64) -> Retained<NSColor> {
    let [r, g, b] = c.map(|v| f64::from(v) / 255.0);
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}

// ---------------------------------------------------------------- colours

pub fn hex(v: u32) -> Px {
    [(v >> 16) & 255, (v >> 8) & 255, v & 255].map(f64::from)
}

pub fn over(top: Px, alpha: f64, under: Px) -> Px {
    [0, 1, 2].map(|c| top[c] * alpha + under[c] * (1.0 - alpha))
}

/// Largest channel difference.
pub fn diff(a: Px, b: Px) -> f64 {
    (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f64::max)
}

pub fn chroma(p: Px) -> f64 {
    p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])
}

pub fn reddish(p: Px) -> bool {
    p[0] > p[1] + 40.0 && p[0] > p[2] + 40.0
}

#[track_caller]
pub fn assert_px(got: Px, want: Px, tolerance: f64, what: &str) {
    assert!(
        diff(got, want) <= tolerance,
        "{what}: got {got:?}, want {want:?} +/- {tolerance}"
    );
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub scale: f64,
}

impl Theme {
    pub fn pick(self, dark: u32, light: u32) -> Px {
        hex(if self.dark { dark } else { light })
    }

    pub fn background(self) -> u8 {
        if self.dark {
            30
        } else {
            245
        }
    }

    pub fn bg(self) -> Px {
        [f64::from(self.background()); 3]
    }

    pub fn vendor(self, v: Vendor) -> Px {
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

    pub fn capsule(self, boosted: bool) -> (f64, f64) {
        match (self.dark, boosted) {
            (true, false) => (0.08, 0.16),
            (false, false) => (0.06, 0.14),
            (true, true) => (0.11, 0.24),
            (false, true) => (0.09, 0.24),
        }
    }

    /// A semantic colour as this appearance composites it on the background.
    pub fn swatch(self, color: fn() -> Retained<NSColor>) -> Px {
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

    pub fn well(self) -> Px {
        self.swatch(NSColor::quaternaryLabelColor)
    }

    pub fn red(self) -> Px {
        self.swatch(NSColor::systemRedColor)
    }
}

pub fn in_appearance(dark: bool, f: impl FnOnce()) {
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
pub fn everywhere(test: impl Fn(Theme)) {
    for dark in [true, false] {
        for scale in [1.0, 2.0] {
            autoreleasepool(|_| test(Theme { dark, scale }));
        }
    }
}

// ---------------------------------------------------------------- scene

pub fn view(disclosure: Disclosure, hovered: Option<Vendor>) -> Preview {
    Preview {
        disclosure,
        hovered,
        toggle_hovered: false,
    }
}

pub const ALL: Preview = Preview {
    disclosure: Disclosure::All,
    hovered: None,
    toggle_hovered: false,
};

pub struct Shot {
    pub canvas: Canvas,
    pub size: NSSize,
    pub parts: Vec<(Part, NSRect)>,
}

impl Shot {
    pub fn frame(&self, part: Part) -> NSRect {
        let found: Vec<_> = self.parts.iter().filter(|(p, _)| *p == part).collect();
        assert_eq!(found.len(), 1, "{part:?} in {:?}", self.parts);
        found[0].1
    }

    pub fn column(&self, v: Vendor) -> NSRect {
        self.frame(Part::Column(v))
    }

    /// The centre line of a vendor's gauge.
    pub fn cx(&self, v: Vendor) -> f64 {
        let f = self.column(v);
        f.origin.x + f.size.width / 2.0
    }

    /// The gauge graphic at a height, on the column's centre line.
    pub fn gauge(&self, v: Vendor, y: f64) -> Px {
        self.canvas.at(self.cx(v), y)
    }

    /// The vertical centres of the meters of a detail row, top first. At
    /// x = 170 only meters are taller than a few points (there is no error
    /// line or credit note in the rows this is used on).
    pub fn meters(&self, v: Vendor, theme: Theme) -> Vec<f64> {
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

pub fn shoot(rows: &[Row], preview: &Preview, theme: Theme) -> Shot {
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

pub fn win(label: Label, pct: u8) -> Window {
    window(label, pct, Reset::At(NOW + 3600), true)
}

/// One pool with a 5-hour and a weekly window.
pub fn plan(pct: u8, weekly: u8) -> Quota {
    pools(vec![pool(vec![
        win(Label::FiveHour, pct),
        win(Label::Week, weekly),
    ])])
}

/// Antigravity's pools, each with one window.
pub fn agy(named: &[(Option<&str>, u8)]) -> Quota {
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

pub fn of(vendor: Vendor, quota: Quota) -> Row {
    row(vendor, quota, NOW)
}

pub fn failed(mut r: Row) -> Row {
    r.error = Some(ProbeError::Failed("example".into()));
    r
}

pub fn four() -> Vec<Row> {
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
pub fn filled(theme: Theme, colour: Px, alpha: f64) -> Px {
    over(colour, alpha, theme.well())
}

/// The gradient's colour at `t`, from `(location, dark, light)` stops.
pub fn stops(theme: Theme, list: &[(f64, u32, u32)], t: f64) -> Px {
    let next = list
        .iter()
        .position(|s| s.0 >= t)
        .unwrap_or(list.len() - 1)
        .max(1);
    let (a, b) = (list[next - 1], list[next]);
    let f = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    over(theme.pick(b.1, b.2), f, theme.pick(a.1, a.2))
}

pub const THREE: [(f64, u32, u32); 3] = [
    (0.0, 0x4F8CFF, 0x3B78E7),
    (0.52, 0x8E75FF, 0x7B61FF),
    (1.0, 0xD96570, 0xC85260),
];
pub const GEMINI: [(f64, u32, u32); 2] = [(0.0, 0x4F8CFF, 0x3B78E7), (1.0, 0x8E75FF, 0x7B61FF)];
pub const OTHER_POOL: [(f64, u32, u32); 2] = [(0.0, 0x8E75FF, 0x7B61FF), (1.0, 0xE87D5A, 0xD46643)];

// ---------------------------------------------------------------- layout

pub fn layout(rows: &[Row], preview: &Preview) -> (NSSize, Vec<(Part, NSRect)>) {
    menu::preview_layout(rows, at(NOW), preview)
}

pub fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// The strongest ink in an area: the pixels furthest from the background,
/// strongest first.
pub fn ink(shot: &Shot, theme: Theme, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<Px> {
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
pub fn gauge_number(shot: &Shot, theme: Theme, v: Vendor) -> Vec<Px> {
    let f = shot.column(v);
    let (x0, x1) = (f.origin.x + 4.0, f.origin.x + f.size.width - 4.0);
    ink(shot, theme, x0, x1, 58.0, 74.0)
}

/// The balance on the right of the DeepSeek detail row.
pub fn balance_readout(shot: &Shot, theme: Theme) -> Vec<Px> {
    let f = shot.frame(Part::Detail(Vendor::DeepSeek));
    let y1 = f.origin.y + f.size.height - 2.0;
    ink(shot, theme, 200.0, 320.0, f.origin.y, y1)
}

#[track_caller]
pub fn assert_neutral(pixels: &[Px], what: &str) {
    for p in pixels {
        assert!(chroma(*p) <= 14.0, "{what} has a hue: {p:?}");
    }
}

#[track_caller]
pub fn assert_red_text(pixels: &[Px], what: &str) {
    assert!(
        pixels.iter().all(|p| reddish(*p)),
        "{what} not red: {pixels:?}"
    );
}

// ---------------------------------------------------------------- hover and focus

/// The accent capsule of a part, as (x0, x1, y0, y1).
pub fn capsule_of(part: Part, f: NSRect) -> (f64, f64, f64, f64) {
    let (y0, y1) = (f.origin.y + 3.0, f.origin.y + f.size.height - 3.0);
    match part {
        Part::Column(_) => (f.origin.x + 3.0, f.origin.x + f.size.width - 3.0, y0, y1),
        _ => (6.0, 330.0, y0, y1),
    }
}

pub fn inside((x0, x1, y0, y1): (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= x0 && x < x1 && y >= y0 && y < y1
}

/// A point of a column's capsule with nothing drawn over it.
pub fn column_point(shot: &Shot, v: Vendor) -> Px {
    shot.canvas.at(shot.column(v).origin.x + 6.0, 40.0)
}

/// A point of a detail capsule with nothing drawn over it.
pub fn detail_point(shot: &Shot, v: Vendor) -> Px {
    let f = shot.frame(Part::Detail(v));
    shot.canvas.at(10.0, f.origin.y + f.size.height / 2.0)
}
