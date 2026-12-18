use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use objc2::rc::{autoreleasepool, Retained, Weak};
use objc2::runtime::Sel;
use objc2::{
    define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::*;
use objc2_foundation::{
    NSAffineTransform, NSArray, NSAttributedString, NSDictionary, NSMutableAttributedString,
    NSPoint, NSPointInRect, NSRect, NSSize, NSString,
};

use crate::icon::{self, Slot};
use crate::model::{
    self, Activity, Disclosure, Pool, ProbeError, Quota, Reset, Row, Today, Vendor, Window,
};
use crate::palette::{self, Meter, Rgb, BAR_ALPHA, FAILED_ALPHA, ORB_ALPHA};
use crate::timefmt;

const WIDTH: f64 = 336.0;
const INSET: f64 = 16.0;
const INNER: f64 = 304.0;
const GAUGE_VALUE_TOP: f64 = 8.0 + 44.0 + 6.0;
const GAUGE_VALUE_HEIGHT: f64 = 16.0;
const GAUGE_NAME_TOP: f64 = GAUGE_VALUE_TOP + GAUGE_VALUE_HEIGHT + 2.0;
const GAUGE_NAME_HEIGHT: f64 = 15.0;
const GAUGE_CAPTION_TOP: f64 = GAUGE_NAME_TOP + GAUGE_NAME_HEIGHT + 1.0;
const GAUGE_CAPTION_HEIGHT: f64 = 13.0;
const GAUGE_HEIGHT: f64 = GAUGE_CAPTION_TOP + GAUGE_CAPTION_HEIGHT + 11.0;
const TOGGLE_HEIGHT: f64 = 28.0;
const EMPTY_BODY: &str =
    "Install and sign in to Claude, Codex, Antigravity or Pi, then choose Refresh.";

pub fn gauge_fill_height(pct: u8) -> f64 {
    match pct {
        0 => 0.0,
        1..=11 => 5.5,
        _ => 44.0 * f64::from(pct.min(100)) / 100.0,
    }
}

pub fn gauge_columns(n: usize) -> Vec<(f64, f64)> {
    if n == 0 {
        return Vec::new();
    }
    let width = 312.0 / n as f64;
    (0..n).map(|i| (12.0 + i as f64 * width, width)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GaugeCell {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The strip height and every gauge cell, for a top-left origin.
pub fn gauge_grid(n: usize) -> (f64, Vec<GaugeCell>) {
    if n == 0 {
        return (0.0, Vec::new());
    }
    if n <= 4 {
        let cells = gauge_columns(n)
            .into_iter()
            .map(|(x, width)| GaugeCell {
                x,
                y: 0.0,
                width,
                height: GAUGE_HEIGHT,
            })
            .collect();
        return (GAUGE_HEIGHT, cells);
    }
    let rows = n.div_ceil(4);
    let mut cells = Vec::with_capacity(n);
    for r in 0..rows {
        let count = (n - r * 4).min(4);
        let start = 12.0 + (312.0 - count as f64 * 78.0) / 2.0;
        for i in 0..count {
            cells.push(GaugeCell {
                x: start + i as f64 * 78.0,
                y: r as f64 * 116.0,
                width: 78.0,
                height: 112.0,
            });
        }
    }
    let strip = rows as f64 * 112.0 + (rows as f64 - 1.0) * 4.0;
    (strip, cells)
}

pub fn value_text(pct: u8) -> String {
    if pct == 0 {
        "Used up".into()
    } else {
        format!("{pct}%")
    }
}

/// The interaction state a menu preview must show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub disclosure: Disclosure,
    pub hovered: Option<Vendor>,
    pub toggle_hovered: bool,
}

/// One visible part of the custom menu content, in display order (columns first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Column(Vendor),
    Detail(Vendor),
    Toggle,
    Empty,
    /// The button on a vendor row that opens its tool in a terminal. Only the
    /// live menu has one; previews draw its glyph as part of the row.
    Launch(Vendor),
}

/// Size of the custom menu content and the frame of every visible part, in
/// points, with a top-left origin.
pub fn preview_layout(
    rows: &[Row],
    now: SystemTime,
    preview: &Preview,
) -> (NSSize, Vec<(Part, NSRect)>) {
    preview_layout_with_activity(rows, &[], now, preview)
}

/// [`preview_layout`] with session counts for the Today line.
pub fn preview_layout_with_activity(
    rows: &[Row],
    activity: &[(Vendor, Activity, SystemTime)],
    now: SystemTime,
    preview: &Preview,
) -> (NSSize, Vec<(Part, NSRect)>) {
    let (size, parts) = preview_content(rows, activity, now, preview.disclosure);
    (
        size,
        parts
            .into_iter()
            .map(|(part, frame, _)| (part, frame))
            .collect(),
    )
}

/// Draws the same content as the live menu, with no background. Works on any
/// thread, like [`icon::image`].
pub fn preview(rows: &[Row], now: SystemTime, preview: &Preview) -> Retained<NSImage> {
    preview_with_activity(rows, &[], now, preview)
}

/// [`preview`] with session counts for the Today line.
pub fn preview_with_activity(
    rows: &[Row],
    activity: &[(Vendor, Activity, SystemTime)],
    now: SystemTime,
    preview: &Preview,
) -> Retained<NSImage> {
    let (size, parts) = preview_content(rows, activity, now, preview.disclosure);
    let columns = parts
        .iter()
        .filter(|(part, _, _)| matches!(part, Part::Column(_)))
        .count();
    let strip = gauge_grid(columns).0;
    let state = *preview;
    let draw = block2::RcBlock::new(move |_: NSRect| {
        autoreleasepool(|_| {
            let dark = dark_appearance();
            for (part, frame, content) in &parts {
                let frame = from_top(*frame, size.height);
                NSGraphicsContext::saveGraphicsState_class();
                let translation = NSAffineTransform::transform();
                translation.translateXBy_yBy(frame.origin.x, frame.origin.y);
                translation.concat();
                content.draw_background(*part, frame.size.width, state, dark);
                content.draw_foreground();
                NSGraphicsContext::restoreGraphicsState_class();
            }
            if matches!(parts.first(), Some((Part::Column(_), _, _))) {
                NSGraphicsContext::saveGraphicsState_class();
                let translation = NSAffineTransform::transform();
                translation.translateXBy_yBy(0.0, size.height - strip);
                translation.concat();
                draw_divider();
                NSGraphicsContext::restoreGraphicsState_class();
            }
        });
        true.into()
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, false, &draw);
    image.setCacheMode(NSImageCacheMode::Never);
    image
}

pub(crate) fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => {
            -(error.duration().as_secs() as i64) - i64::from(error.duration().subsec_nanos() > 0)
        }
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Primary,
    Secondary,
    Tertiary,
    Red,
}

impl Ink {
    fn color(self) -> Retained<NSColor> {
        match self {
            Self::Primary => NSColor::labelColor(),
            Self::Secondary => NSColor::secondaryLabelColor(),
            Self::Tertiary => NSColor::tertiaryLabelColor(),
            Self::Red => NSColor::systemRedColor(),
        }
    }

    fn quota(pct: u8) -> Self {
        if model::is_low_pct(pct) {
            Self::Red
        } else {
            Self::Primary
        }
    }
}

#[derive(PartialEq)]
struct Style {
    font: Retained<NSFont>,
    ink: Ink,
    alpha: f64,
}

impl Style {
    fn prose(size: f64, weight: NSFontWeight, ink: Ink) -> Self {
        Self {
            font: NSFont::systemFontOfSize_weight(size, weight),
            ink,
            alpha: 1.0,
        }
    }

    fn digits(size: f64, weight: NSFontWeight, ink: Ink) -> Self {
        Self {
            font: NSFont::monospacedDigitSystemFontOfSize_weight(size, weight),
            ink,
            alpha: 1.0,
        }
    }

    fn dimmed(mut self, alpha: f64) -> Self {
        self.alpha = alpha;
        self
    }

    fn attributed(
        &self,
        value: &str,
        paragraph: Option<&NSParagraphStyle>,
    ) -> Retained<NSAttributedString> {
        let color = self.ink.color();
        let color = if self.alpha == 1.0 {
            color
        } else {
            color.colorWithAlphaComponent(color.alphaComponent() * self.alpha)
        };
        let mut keys = vec![unsafe { NSFontAttributeName }, unsafe {
            NSForegroundColorAttributeName
        }];
        let mut objects: Vec<&objc2::runtime::AnyObject> = vec![&*self.font, &*color];
        if let Some(paragraph) = paragraph {
            keys.push(unsafe { NSParagraphStyleAttributeName });
            objects.push(paragraph);
        }
        let attributes = NSDictionary::from_slices(&keys, &objects);
        unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(value),
                Some(&attributes),
            )
        }
    }
}

#[derive(PartialEq)]
struct Text {
    value: String,
    frame: NSRect,
    style: Style,
    alignment: NSTextAlignment,
    line_height: Option<f64>,
}

impl Text {
    fn paragraph(&self) -> Retained<NSMutableParagraphStyle> {
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setAlignment(self.alignment);
        if let Some(height) = self.line_height {
            paragraph.setMinimumLineHeight(height);
            paragraph.setMaximumLineHeight(height);
            paragraph.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        } else {
            paragraph.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        }
        paragraph
    }

    fn options(&self) -> NSStringDrawingOptions {
        if self.line_height.is_some() {
            NSStringDrawingOptions::UsesLineFragmentOrigin
        } else {
            NSStringDrawingOptions::UsesLineFragmentOrigin
                | NSStringDrawingOptions::TruncatesLastVisibleLine
        }
    }

    fn draw(&self, height: f64) {
        let paragraph = self.paragraph();
        let string = self.style.attributed(&self.value, Some(&paragraph));
        let mut frame = self.frame;
        if self.line_height.is_none() {
            let line = self
                .style
                .attributed(&self.value, None)
                .size()
                .height
                .ceil();
            frame.origin.y += (frame.size.height - line) / 2.0;
            frame.size.height = line;
        }
        string.drawWithRect_options_context(from_top(frame, height), self.options(), None);
    }

    fn fits(&self) -> bool {
        self.style.attributed(&self.value, None).size().width <= self.frame.size.width
    }

    fn wrap(&mut self, line_height: f64) {
        self.line_height = Some(line_height);
        let paragraph = self.paragraph();
        let string = self.style.attributed(&self.value, Some(&paragraph));
        self.frame.size.height = string
            .boundingRectWithSize_options_context(
                NSSize::new(self.frame.size.width, 100_000.0),
                self.options(),
                None,
            )
            .size
            .height
            .ceil()
            .max(line_height);
    }
}

fn from_top(mut frame: NSRect, height: f64) -> NSRect {
    frame.origin.y = height - frame.origin.y - frame.size.height;
    frame
}

fn capsule(frame: NSRect, radius: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(frame, radius, radius)
}

fn fill(frame: NSRect, radius: f64, color: &NSColor) {
    color.setFill();
    capsule(frame, radius).fill();
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGContextConvertRectToDeviceSpace(context: *mut c_void, rect: NSRect) -> NSRect;
    fn CGContextConvertRectToUserSpace(context: *mut c_void, rect: NSRect) -> NSRect;
}

fn backing_rect(frame: NSRect, adjust: impl FnOnce(NSRect) -> NSRect) -> NSRect {
    let Some(context) = NSGraphicsContext::currentContext() else {
        return frame;
    };
    // The current CTM includes the backing scale and the view's origin.
    // This also works in the offscreen bitmap renderer.
    unsafe {
        let cg = context.CGContext();
        let raw = Retained::as_ptr(&cg).cast_mut().cast();
        CGContextConvertRectToUserSpace(raw, adjust(CGContextConvertRectToDeviceSpace(raw, frame)))
    }
}

fn align_to_pixels(frame: NSRect) -> NSRect {
    backing_rect(frame, |device| {
        let x = device.origin.x.round();
        let y = device.origin.y.round();
        rect(
            x,
            y,
            (device.origin.x + device.size.width).round() - x,
            (device.origin.y + device.size.height).round() - y,
        )
    })
}

fn pixel_height() -> f64 {
    backing_rect(rect(0.0, 0.0, 1.0, 1.0), |mut device| {
        device.size.height = 1.0;
        device
    })
    .size
    .height
}

fn cap_rim(frame: NSRect, radius: f64, edge: f64, sign: f64, color: &NSColor) {
    let x = frame.origin.x;
    let center = x + radius;
    let right = x + frame.size.width;
    let base = edge - sign * radius;
    let tangent = radius * 0.552_284_749_8;
    let point = NSPoint::new;
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(point(x, base));
    path.curveToPoint_controlPoint1_controlPoint2(
        point(center, edge),
        point(x, base + sign * tangent),
        point(center - tangent, edge),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(right, base),
        point(center + tangent, edge),
        point(right, base + sign * tangent),
    );
    // Both curves meet with the same tangent at the sides of the well.
    let inner = edge - sign * pixel_height();
    path.curveToPoint_controlPoint1_controlPoint2(
        point(center, inner),
        point(right, base + sign * tangent),
        point(center + tangent, inner),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(x, base),
        point(center - tangent, inner),
        point(x, base + sign * tangent),
    );
    path.closePath();
    color.setFill();
    path.fill();
}

fn dark_appearance() -> bool {
    let names = NSArray::from_slice(&[unsafe { NSAppearanceNameDarkAqua }, unsafe {
        NSAppearanceNameAqua
    }]);
    NSAppearance::currentDrawingAppearance()
        .bestMatchFromAppearancesWithNames(&names)
        .is_some_and(|name| &*name == unsafe { NSAppearanceNameDarkAqua })
}

fn srgb(Rgb(r, g, b): Rgb, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        alpha,
    )
}

fn well(frame: NSRect, radius: f64, draw_fill: impl FnOnce()) {
    let outline = capsule(frame, radius);
    NSGraphicsContext::saveGraphicsState_class();
    outline.addClip();
    NSColor::quaternaryLabelColor().setFill();
    outline.fill();

    let shadow = NSColor::blackColor().colorWithAlphaComponent(0.18);
    let rim = NSColor::whiteColor().colorWithAlphaComponent(0.12);
    if frame.size.height > frame.size.width {
        cap_rim(
            frame,
            radius,
            frame.origin.y + frame.size.height,
            1.0,
            &shadow,
        );
        cap_rim(frame, radius, frame.origin.y, -1.0, &rim);
    } else {
        // Clip the outer half of the stroke, leaving one pixel inside.
        outline.setLineWidth(2.0 * pixel_height());
        let half = frame.size.height / 2.0;
        for (y, color) in [(frame.origin.y + half, shadow), (frame.origin.y, rim)] {
            NSGraphicsContext::saveGraphicsState_class();
            NSBezierPath::clipRect(rect(frame.origin.x, y, frame.size.width, half));
            color.setStroke();
            outline.stroke();
            NSGraphicsContext::restoreGraphicsState_class();
        }
    }

    draw_fill();
    NSGraphicsContext::restoreGraphicsState_class();
}

#[allow(clippy::too_many_arguments)]
fn liquid(
    frame: NSRect,
    radius: f64,
    pct: u8,
    red: bool,
    vendor: Vendor,
    meter: Meter<'_>,
    dark: bool,
    alpha: f64,
) {
    if pct == 0 {
        return;
    }
    if red {
        fill(
            frame,
            radius,
            &NSColor::systemRedColor().colorWithAlphaComponent(alpha),
        );
        return;
    }
    let stops = palette::fill_stops(vendor, meter, dark);
    let alpha = BAR_ALPHA * alpha;
    if let [(_, color)] = stops.as_slice() {
        fill(frame, radius, &srgb(*color, alpha));
        return;
    }
    let (locations, colors): (Vec<_>, Vec<_>) = stops
        .into_iter()
        .map(|(location, color)| (location, srgb(color, alpha)))
        .unzip();
    let colors = NSArray::from_retained_slice(&colors);
    let gradient = unsafe {
        NSGradient::initWithColors_atLocations_colorSpace(
            NSGradient::alloc(),
            &colors,
            locations.as_ptr(),
            &NSColorSpace::sRGBColorSpace(),
        )
    }
    .expect("vendor palette defines valid gradient stops");
    let angle = if meter == Meter::Gauge { 90.0 } else { 0.0 };
    gradient.drawInBezierPath_angle(&capsule(frame, radius), angle);
}

fn capsule_frame(part: Part, width: f64, height: f64) -> Option<NSRect> {
    let (x, y) = match part {
        Part::Column(_) => (3.0, 3.0),
        Part::Detail(_) => (6.0, 3.0),
        Part::Toggle => (6.0, 2.0),
        Part::Empty | Part::Launch(_) => return None,
    };
    Some(rect(x, y, width - 2.0 * x, height - 2.0 * y))
}

fn draw_capsule(part: Part, width: f64, height: f64, state: Preview, dark: bool) {
    match part {
        Part::Column(vendor) | Part::Detail(vendor) => {
            let hovered = state.hovered == Some(vendor);
            let selected =
                matches!(part, Part::Column(_)) && state.disclosure == Disclosure::Single(vendor);
            if hovered || selected {
                let frame = capsule_frame(part, width, height).unwrap();
                let path = capsule(frame, 8.0);
                let tint = palette::accent(vendor, dark);
                let (fill_alpha, border_alpha) = palette::capsule_alpha(dark, hovered && selected);
                srgb(tint, fill_alpha).setFill();
                path.fill();
                // Clip the outer half of the stroke so it occupies one pixel inside.
                NSGraphicsContext::saveGraphicsState_class();
                path.addClip();
                path.setLineWidth(2.0 * pixel_height());
                srgb(tint, border_alpha).setStroke();
                path.stroke();
                NSGraphicsContext::restoreGraphicsState_class();
            }
        }
        Part::Toggle if state.toggle_hovered => {
            fill(
                capsule_frame(part, width, height).unwrap(),
                6.0,
                &NSColor::labelColor().colorWithAlphaComponent(if dark { 0.08 } else { 0.06 }),
            );
        }
        _ => {}
    }
}

/// A model's own allowance on the same clock as the meter: a 2 x 10 pt mark
/// at what it has left, with a thin rim so it reads on top of the fill.
fn draw_tick(meter: NSRect, pct: u8, alpha: f64) {
    let x = meter.origin.x + meter.size.width * f64::from(pct.min(100)) / 100.0;
    let x = x.clamp(
        meter.origin.x + 1.0,
        meter.origin.x + meter.size.width - 1.0,
    );
    let mark = align_to_pixels(rect(x - 1.0, meter.origin.y - 2.0, 2.0, 10.0));
    let rim = NSColor::windowBackgroundColor();
    fill(
        rect(mark.origin.x - 1.0, mark.origin.y - 1.0, 4.0, 12.0),
        1.5,
        &rim.colorWithAlphaComponent(0.7 * alpha),
    );
    let ink = if pct == 0 {
        NSColor::tertiaryLabelColor()
    } else if model::is_low_pct(pct) {
        NSColor::systemRedColor()
    } else {
        NSColor::labelColor()
    };
    fill(
        mark,
        1.0,
        &ink.colorWithAlphaComponent(ink.alphaComponent() * alpha),
    );
}

fn draw_divider() {
    NSColor::separatorColor().setFill();
    let mut line = align_to_pixels(rect(INSET, 0.0, INNER, pixel_height()));
    if line.origin.y < -1e-6 {
        // The nearest backing row would straddle the view's edge.
        line.origin.y += line.size.height;
    }
    NSBezierPath::fillRect(line);
}

fn draw_chevron(expanded: bool) {
    let path = NSBezierPath::bezierPath();
    // The coordinates are bottom-left and account for the round end caps.
    let (edge, point) = if expanded { (12.0, 16.0) } else { (16.0, 12.0) };
    path.moveToPoint(NSPoint::new(310.7, edge));
    path.lineToPoint(NSPoint::new(314.0, point));
    path.lineToPoint(NSPoint::new(317.3, edge));
    path.setLineWidth(1.4);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    NSColor::tertiaryLabelColor().setStroke();
    path.stroke();
}

/// A chevron and an underscore, centred in the 24 x 22 pt terminal button at
/// x = 300. `y` is the centre of the title line, from the bottom.
fn draw_launch_glyph(y: f64) {
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(NSPoint::new(307.0, y + 3.5));
    path.lineToPoint(NSPoint::new(310.5, y));
    path.lineToPoint(NSPoint::new(307.0, y - 3.5));
    path.moveToPoint(NSPoint::new(312.5, y - 3.5));
    path.lineToPoint(NSPoint::new(317.0, y - 3.5));
    path.setLineWidth(1.4);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    NSColor::secondaryLabelColor().setStroke();
    path.stroke();
}

/// The terminal button's frame in its row, top-left origin.
fn launch_frame(center: f64) -> NSRect {
    rect(300.0, center - 11.0, 24.0, 22.0)
}

fn spinner_x(content: &Content) -> f64 {
    if content.launch.is_some() {
        290.0
    } else {
        314.0
    }
}

#[derive(PartialEq)]
enum Graphic {
    Meter {
        vendor: Vendor,
        pool: Option<String>,
        top: f64,
        pct: u8,
        red: bool,
        alpha: f64,
        /// What other windows on the same clock have left, drawn as ticks.
        ticks: Vec<u8>,
    },
    Gauge {
        vendor: Vendor,
        width: f64,
        slot: Slot,
        red: bool,
        alpha: f64,
    },
}

impl Graphic {
    fn draw(&self, height: f64, state: Preview, dark: bool) {
        match *self {
            Self::Meter {
                vendor,
                ref pool,
                top,
                pct,
                red,
                alpha,
                ref ticks,
            } => {
                let frame = align_to_pixels(from_top(rect(74.0, top + 7.0, 104.0, 6.0), height));
                let portion = rect(
                    frame.origin.x,
                    frame.origin.y,
                    104.0 * f64::from(pct.min(100)) / 100.0,
                    6.0,
                );
                well(frame, 3.0, || {
                    liquid(
                        portion,
                        3.0,
                        pct,
                        red,
                        vendor,
                        Meter::Pool(pool.as_deref()),
                        dark,
                        alpha,
                    )
                });
                for &tick in ticks {
                    draw_tick(frame, tick, alpha);
                }
            }
            Self::Gauge {
                vendor,
                width,
                slot,
                red,
                alpha,
            } => {
                let focus = palette::gauge_alpha(vendor, state.hovered, state.disclosure);
                let alpha = alpha * focus;
                let center = width / 2.0;
                let field = from_top(rect(center - 6.0, 8.0, 12.0, 44.0), height);
                match slot {
                    Slot::Bar(pct) => well(field, 6.0, || {
                        liquid(
                            rect(field.origin.x, field.origin.y, 12.0, gauge_fill_height(pct)),
                            6.0,
                            pct,
                            red,
                            vendor,
                            Meter::Gauge,
                            dark,
                            alpha,
                        )
                    }),
                    Slot::Stub => {
                        let color = NSColor::tertiaryLabelColor();
                        fill(
                            rect(field.origin.x, field.origin.y, 12.0, 9.0),
                            4.5,
                            &color.colorWithAlphaComponent(color.alphaComponent() * focus),
                        );
                    }
                    Slot::Dot => {
                        srgb(palette::accent(vendor, dark), ORB_ALPHA * alpha).setFill();
                        NSBezierPath::bezierPathWithOvalInRect(from_top(
                            rect(center - 7.5, 22.5, 15.0, 15.0),
                            height,
                        ))
                        .fill();
                    }
                    Slot::Ring => {
                        let stroke = 2.5;
                        let diameter = 16.0 - stroke;
                        let ring = NSBezierPath::bezierPathWithOvalInRect(from_top(
                            rect(
                                center - diameter / 2.0,
                                30.0 - diameter / 2.0,
                                diameter,
                                diameter,
                            ),
                            height,
                        ));
                        NSColor::systemRedColor()
                            .colorWithAlphaComponent(alpha)
                            .setStroke();
                        ring.setLineWidth(stroke);
                        ring.stroke();
                    }
                }
            }
        }
    }
}

#[derive(Default, PartialEq)]
struct Content {
    height: f64,
    text: Vec<Text>,
    graphics: Vec<Graphic>,
    tips: Vec<(NSRect, String)>,
    accessibility: String,
    keeps_detail_visible: bool,
    divider: bool,
    chevron: Option<bool>,
    spinner_top: Option<f64>,
    /// The centre of the title line, from the top, when the row has a
    /// terminal button.
    launch: Option<f64>,
}

impl Content {
    fn text(
        &mut self,
        value: impl Into<String>,
        frame: NSRect,
        style: Style,
        alignment: NSTextAlignment,
    ) -> &mut Text {
        self.text.push(Text {
            value: value.into(),
            frame,
            style,
            alignment,
            line_height: None,
        });
        self.text.last_mut().unwrap()
    }

    fn prose(
        &mut self,
        value: impl Into<String>,
        top: f64,
        height: f64,
        style: Style,
    ) -> &mut Text {
        self.text(
            value,
            rect(INSET, top, INNER, height),
            style,
            NSTextAlignment::Left,
        )
    }

    fn draw_background(&self, part: Part, width: f64, state: Preview, dark: bool) {
        draw_capsule(part, width, self.height, state, dark);
        for graphic in &self.graphics {
            graphic.draw(self.height, state, dark);
        }
    }

    fn draw_foreground(&self) {
        for text in &self.text {
            text.draw(self.height);
        }
        if let Some(expanded) = self.chevron {
            draw_chevron(expanded);
        }
        if let Some(center) = self.launch {
            draw_launch_glyph(self.height - center);
        }
        if self.divider {
            draw_divider();
        }
    }
}

/// The ink a gauge slot gives its number: a stale or empty gauge is tertiary,
/// an orb primary, a ring red, and a bar red when low.
fn slot_ink(slot: Slot) -> Ink {
    match slot {
        Slot::Stub | Slot::Bar(0) => Ink::Tertiary,
        Slot::Bar(pct) => Ink::quota(pct),
        Slot::Dot => Ink::Primary,
        Slot::Ring => Ink::Red,
    }
}

fn gauge(row: &Row, now: SystemTime, slot: Slot, width: f64, height: f64) -> Content {
    let mut content = Content {
        height,
        keeps_detail_visible: row.error.is_some(),
        ..Content::default()
    };
    let quota = row.last_good.as_ref().map(|reading| &reading.quota);
    let (value, ink, red) = match quota {
        Some(Quota::Credits(c)) if c.limit_cents.is_some() => {
            let used_up = c.remaining_cents == 0;
            let low = model::is_low_credits(c) && !used_up;
            let value = if used_up {
                "Used up".into()
            } else {
                model::money_text(c.remaining_cents, c.currency)
            };
            // A low capped credit is red even above 14%, but a stale one is not.
            let ink = match slot {
                Slot::Stub => Ink::Tertiary,
                _ if low => Ink::Red,
                _ => slot_ink(slot),
            };
            (value, ink, low)
        }
        Some(Quota::Credits(c)) => (
            model::money_text(c.remaining_cents, c.currency),
            slot_ink(slot),
            false,
        ),
        Some(quota) => {
            let value =
                model::vendor_value(quota).map_or_else(|| "–".into(), |pct| format!("{pct}%"));
            (
                value,
                slot_ink(slot),
                matches!(slot, Slot::Bar(pct) if model::is_low_pct(pct)),
            )
        }
        None => ("–".into(), slot_ink(slot), false),
    };
    let alpha = if row.error.is_some() {
        FAILED_ALPHA
    } else {
        1.0
    };
    let value_alpha = if slot == Slot::Stub { 1.0 } else { alpha };
    content.graphics.push(Graphic::Gauge {
        vendor: row.vendor,
        width,
        slot,
        red,
        alpha,
    });
    content.text(
        value,
        rect(0.0, GAUGE_VALUE_TOP, width, GAUGE_VALUE_HEIGHT),
        Style::digits(13.0, unsafe { NSFontWeightSemibold }, ink).dimmed(value_alpha),
        NSTextAlignment::Center,
    );
    content.text(
        row.vendor.name(),
        rect(0.0, GAUGE_NAME_TOP, width, GAUGE_NAME_HEIGHT),
        Style::prose(12.0, unsafe { NSFontWeightRegular }, Ink::Secondary),
        NSTextAlignment::Center,
    );
    let caption = timefmt::gauge_caption(row, unix_seconds(now));
    if !caption.is_empty() {
        let ink = if row.error.is_some() {
            Ink::Secondary
        } else {
            Ink::Tertiary
        };
        content.text(
            caption,
            rect(0.0, GAUGE_CAPTION_TOP, width, GAUGE_CAPTION_HEIGHT),
            Style::digits(11.0, unsafe { NSFontWeightRegular }, ink),
            NSTextAlignment::Center,
        );
    }
    content.accessibility = model::accessibility_label(std::slice::from_ref(row), now);
    content
}

#[allow(clippy::too_many_arguments)]
fn metric_row(
    content: &mut Content,
    vendor: Vendor,
    pool: Option<&str>,
    top: f64,
    pct: u8,
    red: bool,
    alpha: f64,
    label: &str,
    value: &str,
    value_style: Style,
    trailing: &str,
    trailing_ink: Ink,
    trailing_tip: impl FnOnce(bool) -> Option<String>,
    ticks: Vec<u8>,
) {
    let regular = unsafe { NSFontWeightRegular };
    let label_frame = rect(16.0, top, 48.0, 20.0);
    if !content
        .text(
            label,
            label_frame,
            Style::prose(12.5, regular, Ink::Secondary),
            NSTextAlignment::Left,
        )
        .fits()
    {
        content.tips.push((label_frame, label.into()));
    }
    content.graphics.push(Graphic::Meter {
        vendor,
        pool: pool.map(str::to_owned),
        top,
        pct,
        red,
        alpha,
        ticks,
    });
    content.text(
        value,
        rect(188.0, top, 54.0, 20.0),
        value_style.dimmed(alpha),
        NSTextAlignment::Right,
    );
    let trailing_frame = rect(252.0, top, 68.0, 20.0);
    let trailing_fits = content
        .text(
            trailing,
            trailing_frame,
            Style::digits(12.0, regular, trailing_ink).dimmed(alpha),
            NSTextAlignment::Right,
        )
        .fits();
    if let Some(tip) = trailing_tip(trailing_fits) {
        content.tips.push((trailing_frame, tip));
    }
}

#[allow(clippy::too_many_arguments)]
fn window_row(
    content: &mut Content,
    vendor: Vendor,
    pool: &Pool,
    window: &Window,
    ticks: &[&Window],
    top: f64,
    now: i64,
    alpha: f64,
) {
    let regular = unsafe { NSFontWeightRegular };
    let medium = unsafe { NSFontWeightMedium };
    let label = window.label.text();
    let value = value_text(window.left_pct);
    let value_style = if window.left_pct == 0 {
        Style::prose(12.0, regular, Ink::Tertiary)
    } else {
        Style::digits(12.5, medium, Ink::quota(window.left_pct))
    };
    let reset = timefmt::reset_text(&window.resets, now);
    metric_row(
        content,
        vendor,
        pool.name.as_deref(),
        top,
        window.left_pct,
        model::is_low_pct(window.left_pct),
        alpha,
        label,
        &value,
        value_style,
        &reset,
        Ink::Secondary,
        |reset_fits| match &window.resets {
            Reset::Text(text) if !reset_fits => Some(text.clone()),
            Reset::At(_) => timefmt::reset_tooltip(&window.resets),
            _ => None,
        },
        ticks.iter().map(|tick| tick.left_pct).collect(),
    );
    content
        .accessibility
        .push_str(&format!(", {label} {value}"));
    if !ticks.is_empty() {
        let mut tip = format!("All models: {}", left_text(window.left_pct));
        for tick in ticks {
            let name = tick.label.text();
            tip.push_str(&format!("\n{name}: {}", left_text(tick.left_pct)));
            content
                .accessibility
                .push_str(&format!(", {name} {}", value_text(tick.left_pct)));
        }
        if let Some(reset) = timefmt::reset_tooltip(&window.resets) {
            tip.push('\n');
            tip.push_str(&reset);
        }
        content.tips.push((rect(74.0, top, 104.0, 20.0), tip));
    }
    if !reset.is_empty() {
        content.accessibility.push_str(&format!(", resets {reset}"));
    }
}

fn left_text(pct: u8) -> String {
    if pct == 0 {
        "used up".into()
    } else {
        format!("{pct}% left")
    }
}

/// A single-model window drawn as a tick on its pool's Week meter rather than
/// as a row of its own: one that resets at the same moment as the Week window.
pub fn on_week_clock(pool: &Pool, window: &Window) -> bool {
    matches!(window.label, model::Label::Other(_))
        && !matches!(window.resets, Reset::Unknown)
        && pool
            .windows
            .iter()
            .any(|week| week.label == model::Label::Week && week.resets == window.resets)
}

fn credit_row(content: &mut Content, row: &Row, credits: &model::Credits, top: f64, alpha: f64) {
    let regular = unsafe { NSFontWeightRegular };
    let medium = unsafe { NSFontWeightMedium };
    let pct = model::credits_pct(credits).unwrap_or(0);
    let used_up = credits.remaining_cents == 0;
    let low = model::is_low_credits(credits) && !used_up;
    let remaining = model::money_text(credits.remaining_cents, credits.currency);
    let limit = credits
        .limit_cents
        .map(|limit| model::money_text(limit, credits.currency));
    let value = if used_up {
        "Used up".into()
    } else {
        remaining.clone()
    };
    let value_style = if used_up {
        Style::prose(12.0, regular, Ink::Tertiary)
    } else {
        Style::digits(12.5, medium, if low { Ink::Red } else { Ink::Primary })
    };
    let trailing = limit
        .as_ref()
        .map_or_else(String::new, |limit| format!("/ {limit}"));
    let tip = limit.as_ref().map(|limit| {
        let mut tip = format!("{remaining} of {limit} left");
        if let Some(reset) = timefmt::reset_tooltip(&credits.resets) {
            tip.push_str(". ");
            tip.push_str(&reset);
        }
        tip
    });
    metric_row(
        content,
        row.vendor,
        None,
        top,
        pct,
        low,
        alpha,
        "Credits",
        &value,
        value_style,
        &trailing,
        if low { Ink::Red } else { Ink::Secondary },
        |_| None,
        Vec::new(),
    );
    if let Some(tip) = tip {
        content.tips.push((rect(188.0, top, 132.0, 20.0), tip));
    }
    content.accessibility.push_str(&format!(
        ", {remaining} of {} left",
        limit.as_deref().unwrap_or_default()
    ));
    if !credits.available {
        content.accessibility.push_str(", unavailable");
    }
}

/// Where a value on the title line ends, clear of the button and spinner.
fn value_right(launch: bool, spinning: bool) -> f64 {
    match (launch, spinning) {
        (true, true) => 280.0,
        (true, false) => 294.0,
        (false, true) => 298.0,
        (false, false) => 320.0,
    }
}

fn vendor_content(row: &Row, now: SystemTime, spinning: bool) -> Content {
    let regular = unsafe { NSFontWeightRegular };
    let medium = unsafe { NSFontWeightMedium };
    let semibold = unsafe { NSFontWeightSemibold };
    let name = row.vendor.name();
    let quota = row.last_good.as_ref().map(|reading| &reading.quota);
    let title_height = if matches!(
        quota,
        Some(
            Quota::NoPlanLimits
                | Quota::Credits(model::Credits {
                    limit_cents: None,
                    ..
                })
        )
    ) {
        22.0
    } else {
        18.0
    };
    let mut content = Content {
        accessibility: name.into(),
        divider: true,
        spinner_top: spinning.then_some(10.0 + title_height / 2.0),
        launch: crate::launch::launches(row.vendor).then_some(10.0 + title_height / 2.0),
        ..Content::default()
    };
    content.prose(
        name,
        10.0,
        title_height,
        Style::prose(13.5, semibold, Ink::Primary),
    );
    let alpha = if row.error.is_some() {
        FAILED_ALPHA
    } else {
        1.0
    };
    let mut top = 10.0 + title_height;
    match quota {
        Some(Quota::Pools {
            pools,
            reset_credit,
            extra_credits,
        }) => {
            top += 4.0;
            for (index, pool) in pools.iter().enumerate() {
                if index > 0 {
                    top += 8.0;
                }
                if let Some(name) = &pool.name {
                    content.prose(name, top, 16.0, Style::prose(12.0, medium, Ink::Secondary));
                    content.accessibility.push_str(&format!(", {name}"));
                    top += 18.0;
                }
                let ticks: Vec<&Window> = pool
                    .windows
                    .iter()
                    .filter(|window| on_week_clock(pool, window))
                    .collect();
                let rows = pool
                    .windows
                    .iter()
                    .filter(|window| !on_week_clock(pool, window));
                for (index, window) in rows.enumerate() {
                    if index > 0 {
                        top += 2.0;
                    }
                    let window_ticks: &[&Window] = if window.label == model::Label::Week {
                        &ticks
                    } else {
                        &[]
                    };
                    window_row(
                        &mut content,
                        row.vendor,
                        pool,
                        window,
                        window_ticks,
                        top,
                        unix_seconds(now),
                        alpha,
                    );
                    top += 20.0;
                }
            }
            if let Some(credit) = reset_credit.as_ref().filter(|credit| credit.count > 0) {
                top += 6.0;
                let note = timefmt::credit_text(credit);
                content.prose(
                    &note,
                    top,
                    16.0,
                    Style::prose(12.0, regular, Ink::Tertiary).dimmed(alpha),
                );
                content.accessibility.push_str(&format!(", {note}"));
                top += 16.0;
            }
            if let Some(credits) = extra_credits {
                top += 6.0;
                let note = model::credits_note(credits);
                let ink = if model::is_low_credits(credits) {
                    Ink::Red
                } else {
                    Ink::Tertiary
                };
                content.prose(
                    &note,
                    top,
                    16.0,
                    Style::prose(12.0, regular, ink).dimmed(alpha),
                );
                content.accessibility.push_str(&format!(", {note}"));
                top += 16.0;
            }
        }
        Some(Quota::Credits(c)) if c.limit_cents.is_some() => {
            top += 4.0;
            credit_row(&mut content, row, c, top, alpha);
            top += 20.0;
        }
        Some(Quota::Credits(c)) => {
            let ink = if model::is_low_credits(c) {
                Ink::Red
            } else {
                Ink::Primary
            };
            let value = match c.limit_cents {
                Some(limit) => format!(
                    "{} of {} left",
                    model::money_text(c.remaining_cents, c.currency),
                    model::money_text(limit, c.currency)
                ),
                None => format!("{} left", model::money_text(c.remaining_cents, c.currency)),
            };
            let right = value_right(content.launch.is_some(), spinning);
            content.text(
                &value,
                rect(100.0, 10.0, right - 100.0, 22.0),
                Style::digits(13.0, medium, ink).dimmed(alpha),
                NSTextAlignment::Right,
            );
            content.accessibility.push_str(&format!(", {value}"));
            if !c.available {
                content.accessibility.push_str(", unavailable");
            }
        }
        Some(Quota::NoPlanLimits) => {
            let value = "API key, no plan limits";
            let right = value_right(content.launch.is_some(), spinning);
            content.text(
                value,
                rect(100.0, 10.0, right - 100.0, 22.0),
                Style::prose(12.0, regular, Ink::Secondary).dimmed(alpha),
                NSTextAlignment::Right,
            );
            content.accessibility.push_str(&format!(", {value}"));
        }
        None if row.error.is_none() => {
            content.prose(
                "Not read yet",
                top + 4.0,
                16.0,
                Style::prose(12.0, regular, Ink::Secondary),
            );
            content.accessibility.push_str(", not read yet");
            top += 20.0;
        }
        None => {}
    }
    if row.error.is_some() {
        if let Some(error) = model::error_line(row) {
            top += 6.0;
            let line = content.prose(
                &error,
                top,
                0.0,
                Style::prose(12.0, regular, Ink::Secondary),
            );
            line.wrap(16.0);
            let frame = line.frame;
            top += frame.size.height;
            if let Some(ProbeError::Failed(reason)) = &row.error {
                content.tips.push((frame, reason.clone()));
            }
            content.accessibility.push_str(&format!(", {error}"));
        }
    }
    content.height = (top + 11.0).ceil();
    content
}

pub const TODAY_HEIGHT: f64 = 26.0;

/// "Sessions in the last 24h" and the total, with each vendor's own count in
/// the tooltip.
fn today_content(today: &Today) -> Content {
    let regular = unsafe { NSFontWeightRegular };
    let medium = unsafe { NSFontWeightMedium };
    let label = "Sessions in the last 24h";
    let total = format!("{}{}", today.sessions, if today.more { "+" } else { "" });
    let mut content = Content {
        height: TODAY_HEIGHT,
        divider: true,
        accessibility: format!("{label}, {total}"),
        ..Content::default()
    };
    content.text(
        label,
        rect(INSET, 5.0, 220.0, 16.0),
        Style::prose(12.0, regular, Ink::Secondary),
        NSTextAlignment::Left,
    );
    content.text(
        &total,
        rect(240.0, 5.0, 80.0, 16.0),
        Style::digits(12.5, medium, Ink::Primary),
        NSTextAlignment::Right,
    );
    let mut tip = Vec::new();
    for (vendor, counts) in &today.vendors {
        let line = format!(
            "{}: {}",
            vendor.name(),
            model::activity_text(*vendor, counts)
        );
        content.accessibility.push_str(&format!(". {line}"));
        tip.push(line);
    }
    tip.push("Counted on this Mac".into());
    content
        .tips
        .push((rect(0.0, 0.0, WIDTH, TODAY_HEIGHT), tip.join("\n")));
    content
}

fn empty_content() -> Content {
    let mut content = Content {
        accessibility: format!("No supported tools found. {EMPTY_BODY}"),
        divider: true,
        ..Content::default()
    };
    content.prose(
        "No supported tools found",
        14.0,
        18.0,
        Style::prose(13.5, unsafe { NSFontWeightSemibold }, Ink::Primary),
    );
    let body = content.prose(
        EMPTY_BODY,
        38.0,
        0.0,
        Style::prose(12.5, unsafe { NSFontWeightRegular }, Ink::Secondary),
    );
    body.wrap(17.0);
    content.height = (38.0 + body.frame.size.height + 15.0).ceil();
    content
}

fn toggle_content(disclosure: Disclosure) -> Content {
    let expanded = disclosure == Disclosure::All;
    let title = if expanded {
        "Hide details"
    } else {
        "Show details"
    };
    let mut content = Content {
        height: TOGGLE_HEIGHT,
        accessibility: title.into(),
        divider: true,
        chevron: Some(expanded),
        ..Content::default()
    };
    content.prose(
        title,
        0.0,
        TOGGLE_HEIGHT,
        Style::prose(13.0, unsafe { NSFontWeightRegular }, Ink::Primary),
    );
    content
}

#[derive(Default)]
struct Interaction {
    active: Cell<Option<Part>>,
    disclosure: Cell<Disclosure>,
    views: RefCell<Vec<(Part, Weak<QuotaView>)>>,
}

impl Interaction {
    fn set_disclosure(&self, disclosure: Disclosure) {
        if self.disclosure.replace(disclosure) != disclosure {
            self.redraw(|part| matches!(part, Part::Column(_)));
        }
    }

    fn preview(&self) -> Preview {
        let active = self.active.get();
        Preview {
            disclosure: self.disclosure.get(),
            hovered: match active {
                Some(Part::Column(vendor) | Part::Detail(vendor) | Part::Launch(vendor)) => {
                    Some(vendor)
                }
                _ => None,
            },
            toggle_hovered: active == Some(Part::Toggle),
        }
    }

    fn set_hover(&self, part: Option<Part>) {
        let old = self.active.replace(part);
        if old != part {
            self.redraw(|candidate| {
                matches!(candidate, Part::Column(_))
                    || Some(candidate) == old
                    || Some(candidate) == part
                    || matches!(candidate, Part::Detail(v) if old == Some(Part::Column(v))
                        || part == Some(Part::Column(v))
                        || old == Some(Part::Launch(v))
                        || part == Some(Part::Launch(v)))
            });
        }
    }

    fn clear_part(&self, part: Part) {
        if self.active.get() == Some(part) {
            self.set_hover(None);
        }
    }

    fn redraw(&self, affected: impl Fn(Part) -> bool) {
        let mut redraw = Vec::new();
        self.views.borrow_mut().retain(|(part, view)| {
            let Some(view) = view.load() else {
                return false;
            };
            if affected(*part) {
                redraw.push(view);
            }
            true
        });
        for view in redraw {
            view.setNeedsDisplay(true);
        }
    }
}

fn draw_spinner(x: f64, y: f64, phase: u8) {
    let path = NSBezierPath::bezierPath();
    path.setLineWidth(1.0);
    path.setLineCapStyle(NSLineCapStyle::Round);
    let ink = NSColor::secondaryLabelColor();
    for index in 0..8 {
        let angle = f64::from(index) * std::f64::consts::TAU / 8.0;
        let (dx, dy) = angle.sin_cos();
        let opacity = 1.0 - f64::from((index + 8 - phase) % 8) * 0.11;
        ink.colorWithAlphaComponent(ink.alphaComponent() * opacity)
            .setStroke();
        path.moveToPoint(NSPoint::new(x + 3.0 * dx, y + 3.0 * dy));
        path.lineToPoint(NSPoint::new(x + 5.5 * dx, y + 5.5 * dy));
        path.stroke();
        path.removeAllPoints();
    }
}

// Keep semantic text and dividers vibrant. The drawing surface beneath them
// opts out so AppKit's vibrancy blend does not alter vendor sRGB colours.
struct ForegroundState {
    content: RefCell<Rc<Content>>,
    spinner_phase: Cell<u8>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ForegroundState]
    struct ForegroundView;

    impl ForegroundView {
        #[unsafe(method(allowsVibrancy))]
        fn allows_vibrancy(&self) -> bool { true }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _: NSPoint) -> Option<Retained<NSView>> { None }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            autoreleasepool(|_| {
                let content = Rc::clone(&self.ivars().content.borrow());
                content.draw_foreground();
                if let Some(top) = content.spinner_top {
                    draw_spinner(
                        spinner_x(&content),
                        content.height - top,
                        self.ivars().spinner_phase.get(),
                    );
                }
            });
        }
    }
);

struct ViewState {
    foreground: Retained<ForegroundView>,
    tips: RefCell<Vec<Retained<NSString>>>,
    part: Part,
    interaction: Rc<Interaction>,
    attached: Cell<bool>,
}

fn gauge_help(disclosure: Disclosure, vendor: Vendor, keeps_detail_visible: bool) -> &'static str {
    match disclosure {
        Disclosure::All => "Press to show only this vendor’s details.",
        Disclosure::Single(selected) if selected == vendor => {
            if keeps_detail_visible {
                "Press to stop showing only this vendor."
            } else {
                "Press to hide this vendor’s details."
            }
        }
        _ => "Press to show this vendor’s details.",
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ViewState]
    struct QuotaView;

    impl QuotaView {
        #[unsafe(method(allowsVibrancy))]
        fn allows_vibrancy(&self) -> bool { false }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            autoreleasepool(|_| {
                let state = self.ivars();
                if let Part::Launch(_) = state.part {
                    if state.interaction.active.get() == Some(state.part) {
                        let dark = dark_appearance();
                        fill(
                            self.bounds(),
                            6.0,
                            &NSColor::labelColor()
                                .colorWithAlphaComponent(if dark { 0.08 } else { 0.06 }),
                        );
                    }
                } else if state.part != Part::Empty {
                    let content = Rc::clone(&state.foreground.ivars().content.borrow());
                    content.draw_background(
                        state.part, self.bounds().size.width, state.interaction.preview(), dark_appearance(),
                    );
                }
            });
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _: &NSEvent) {
            let state = self.ivars();
            if state.attached.get() {
                state.interaction.set_hover(Some(state.part));
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            let state = self.ivars();
            // SAFETY: the view is alive for this call; its superview is the row.
            let row = unsafe { self.superview() };
            if let (Part::Launch(vendor), Some(row)) = (state.part, row) {
                // Back on the row: keep it lit, since its own area never left.
                let point = row.convertPoint_fromView(event.locationInWindow(), None);
                if state.interaction.active.get() == Some(state.part)
                    && NSPointInRect(point, row.bounds())
                {
                    state.interaction.set_hover(Some(Part::Detail(vendor)));
                    return;
                }
            }
            state.interaction.clear_part(state.part);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if !self.is_button() {
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            if self.is_button() {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
                if NSPointInRect(point, self.bounds()) {
                    self.press();
                }
            } else {
                let _: () = unsafe { msg_send![super(self), mouseUp: event] };
            }
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            self.press()
        }

        #[unsafe(method(isAccessibilitySelected))]
        fn accessibility_selected(&self) -> bool {
            self.selected()
        }

        #[unsafe(method(isAccessibilitySelectorAllowed:))]
        fn accessibility_selector_allowed(&self, selector: Sel) -> bool {
            if selector == sel!(accessibilityPerformPress) {
                self.is_button()
            } else if selector == sel!(isAccessibilitySelected) {
                matches!(self.ivars().part, Part::Column(_))
            } else {
                unsafe { msg_send![super(self), isAccessibilitySelectorAllowed: selector] }
            }
        }

        #[unsafe(method_id(accessibilityHelp))]
        fn accessibility_help(&self) -> Option<Retained<NSString>> {
            let state = self.ivars();
            if let Part::Column(vendor) = state.part {
                let content = state.foreground.ivars().content.borrow();
                Some(NSString::from_str(gauge_help(
                    state.interaction.disclosure.get(), vendor, content.keeps_detail_visible,
                )))
            } else {
                None
            }
        }

        #[unsafe(method_id(view:stringForToolTip:point:userData:))]
        fn tooltip(&self, _: &NSView, _: isize, _: NSPoint, data: *mut c_void) -> Option<Retained<NSString>> {
            self.ivars().tips.borrow().get(data as usize).cloned()
        }
    }
);

impl QuotaView {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        part: Part,
        interaction: Rc<Interaction>,
    ) -> Retained<Self> {
        let foreground: Retained<ForegroundView> = unsafe {
            msg_send![
                super(ForegroundView::alloc(mtm).set_ivars(ForegroundState {
                    content: RefCell::default(),
                    spinner_phase: Cell::new(0),
                })),
                initWithFrame: rect(0.0, 0.0, frame.size.width, frame.size.height)
            ]
        };
        let state = ViewState {
            foreground,
            tips: RefCell::default(),
            part,
            interaction,
            attached: Cell::new(false),
        };
        let view: Retained<Self> =
            unsafe { msg_send![super(Self::alloc(mtm).set_ivars(state)), initWithFrame: frame] };
        view.addSubview(&view.ivars().foreground);
        if part != Part::Empty {
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSRect::ZERO,
                    NSTrackingAreaOptions::MouseEnteredAndExited
                        | NSTrackingAreaOptions::ActiveAlways
                        | NSTrackingAreaOptions::InVisibleRect,
                    Some(&view),
                    None,
                )
            };
            view.addTrackingArea(&area);
            let mut views = view.ivars().interaction.views.borrow_mut();
            views.retain(|(_, view)| view.load().is_some());
            views.push((part, Weak::new(&view)));
        }
        view
    }

    fn is_button(&self) -> bool {
        matches!(
            self.ivars().part,
            Part::Column(_) | Part::Toggle | Part::Launch(_)
        )
    }

    fn selected(&self) -> bool {
        let state = self.ivars();
        matches!(state.part, Part::Column(v) if state.interaction.disclosure.get() == Disclosure::Single(v))
    }

    fn press(&self) -> bool {
        if self.is_button() && self.ivars().attached.get() {
            match self.ivars().part {
                Part::Launch(vendor) => crate::app::launch(vendor),
                part => crate::app::disclose(part),
            }
            true
        } else {
            false
        }
    }

    fn set_attached(&self, attached: bool) {
        let state = self.ivars();
        state.attached.set(attached);
        if !attached {
            state.interaction.clear_part(state.part);
        }
    }

    // Return whether AppKit needs to recalculate the item's menu height.
    fn update(&self, content: Content, frame: NSRect) -> bool {
        let state = self.ivars();
        let old_frame = self.frame();
        if old_frame != frame {
            self.setFrame(frame);
        }
        let resized = old_frame.size != frame.size;
        if resized {
            state
                .foreground
                .setFrame(rect(0.0, 0.0, frame.size.width, frame.size.height));
        }
        let stored = &state.foreground.ivars().content;
        let previous = Rc::clone(&stored.borrow());
        if *previous == content && !resized {
            return false;
        }
        let content = Rc::new(content);
        stored.replace(content.clone());
        if previous.tips != content.tips || (resized && !content.tips.is_empty()) {
            self.removeAllToolTips();
            state.tips.replace(
                content
                    .tips
                    .iter()
                    .map(|(_, tip)| NSString::from_str(tip))
                    .collect(),
            );
            for (index, (frame, _)) in content.tips.iter().enumerate() {
                unsafe {
                    self.addToolTipRect_owner_userData(
                        from_top(*frame, content.height),
                        self,
                        index as *mut c_void,
                    );
                }
            }
        }
        if previous.accessibility != content.accessibility {
            self.setAccessibilityElement(!content.accessibility.is_empty());
            if !content.accessibility.is_empty() {
                let role = if self.is_button() {
                    unsafe { NSAccessibilityButtonRole }
                } else {
                    unsafe { NSAccessibilityStaticTextRole }
                };
                self.setAccessibilityRole(Some(role));
                let label = NSString::from_str(&content.accessibility);
                self.setAccessibilityLabel(Some(&label));
            }
        }
        self.setNeedsDisplay(true);
        state.foreground.setNeedsDisplay(true);
        resized
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Gauge,
    Today,
    Vendor(Vendor),
    Toggle,
    Empty,
}

impl Section {
    fn part(self) -> Part {
        match self {
            Self::Vendor(vendor) => Part::Detail(vendor),
            Self::Toggle => Part::Toggle,
            Self::Gauge | Self::Today | Self::Empty => Part::Empty,
        }
    }

    fn content(
        self,
        rows: &[Row],
        today: Option<&Today>,
        now: SystemTime,
        disclosure: Disclosure,
        busy: Option<Vendor>,
    ) -> Content {
        match self {
            Self::Today => today.map(today_content).unwrap_or_default(),
            Self::Gauge => Content {
                height: gauge_grid(visible_gauges(rows, now).len()).0,
                divider: true,
                ..Content::default()
            },
            Self::Vendor(vendor) => vendor_content(
                rows.iter().find(|row| row.vendor == vendor).unwrap(),
                now,
                busy == Some(vendor),
            ),
            Self::Toggle => toggle_content(disclosure),
            Self::Empty => empty_content(),
        }
    }
}

fn sections(
    rows: &[Row],
    disclosure: Disclosure,
    has_gauges: bool,
    has_today: bool,
) -> Vec<Section> {
    if rows.is_empty() {
        return vec![Section::Empty];
    }
    let mut sections = Vec::new();
    if has_gauges {
        sections.push(Section::Gauge);
    }
    if has_today {
        sections.push(Section::Today);
    }
    sections.extend(
        model::detail_vendors(rows, disclosure)
            .into_iter()
            .map(Section::Vendor),
    );
    sections.push(Section::Toggle);
    sections
}

fn reconcile_disclosure(disclosure: Disclosure, gauges: &[(&Row, Slot)]) -> Disclosure {
    match disclosure {
        Disclosure::Single(vendor) if !gauges.iter().any(|(row, _)| row.vendor == vendor) => {
            Disclosure::Collapsed
        }
        _ => disclosure,
    }
}

fn disclosure_after_press(
    current: Disclosure,
    part: Part,
    mut columns: impl Iterator<Item = Vendor>,
) -> Disclosure {
    match part {
        Part::Column(vendor) if columns.any(|visible| visible == vendor) => {
            current.toggle_vendor(vendor)
        }
        Part::Toggle => current.toggle_all(),
        _ => current,
    }
}

fn preview_content(
    rows: &[Row],
    activity: &[(Vendor, Activity, SystemTime)],
    now: SystemTime,
    disclosure: Disclosure,
) -> (NSSize, Vec<(Part, NSRect, Content)>) {
    let gauges = visible_gauges(rows, now);
    let today = model::today(rows, activity, now);
    let mut parts = Vec::new();
    let mut top = 0.0;
    for section in sections(rows, disclosure, !gauges.is_empty(), today.is_some()) {
        if section == Section::Gauge {
            let (strip, cells) = gauge_grid(gauges.len());
            for ((row, slot), cell) in gauges.iter().zip(cells) {
                parts.push((
                    Part::Column(row.vendor),
                    rect(cell.x, cell.y, cell.width, cell.height),
                    gauge(row, now, *slot, cell.width, cell.height),
                ));
            }
            top += strip;
        } else {
            let content = section.content(rows, today.as_ref(), now, disclosure, None);
            let height = content.height;
            parts.push((section.part(), rect(0.0, top, WIDTH, height), content));
            top += height;
        }
    }
    (NSSize::new(WIDTH, top), parts)
}

struct Item {
    section: Section,
    item: Retained<NSMenuItem>,
    view: Retained<QuotaView>,
}

pub(crate) struct MenuContent {
    interaction: Rc<Interaction>,
    items: Vec<Item>,
    folded: Vec<Item>,
    columns: Vec<(Vendor, Retained<QuotaView>)>,
    launchers: Vec<(Vendor, Retained<QuotaView>)>,
}

impl MenuContent {
    pub(crate) fn new() -> Self {
        Self {
            interaction: Rc::default(),
            items: Vec::new(),
            folded: Vec::new(),
            columns: Vec::new(),
            launchers: Vec::new(),
        }
    }

    pub(crate) fn clear_hover(&self) {
        self.interaction.set_hover(None);
    }

    pub(crate) fn disclose(&self, part: Part) {
        let current = self.interaction.disclosure.get();
        let next = disclosure_after_press(
            current,
            part,
            self.columns.iter().map(|(vendor, _)| *vendor),
        );
        self.interaction.set_disclosure(next);
    }

    fn detail(&self, vendor: Vendor) -> Option<&QuotaView> {
        self.items
            .iter()
            .find(|item| item.section == Section::Vendor(vendor))
            .map(|item| &*item.view)
    }

    pub(crate) fn shows_detail(&self, vendor: Vendor) -> bool {
        self.detail(vendor).is_some()
    }

    pub(crate) fn advance_spinner(&self, vendor: Vendor) {
        if let Some(view) = self.detail(vendor) {
            let foreground = &view.ivars().foreground;
            let phase = &foreground.ivars().spinner_phase;
            phase.set((phase.get() + 1) % 8);
            foreground.setNeedsDisplay(true);
        }
    }

    pub(crate) fn update(
        &mut self,
        mtm: MainThreadMarker,
        menu: &NSMenu,
        rows: &[Row],
        activity: &[(Vendor, Activity, SystemTime)],
        now: SystemTime,
        busy: Option<Vendor>,
    ) {
        let gauges = visible_gauges(rows, now);
        let today = model::today(rows, activity, now);
        let disclosure = reconcile_disclosure(self.interaction.disclosure.get(), &gauges);
        self.interaction.set_disclosure(disclosure);
        let wanted = sections(rows, disclosure, !gauges.is_empty(), today.is_some());
        let has_vendor = |section| matches!(section, Section::Vendor(vendor) if rows.iter().any(|row| row.vendor == vendor));
        let mut index = 0;
        while index < self.items.len() {
            if wanted.contains(&self.items[index].section) {
                index += 1;
            } else {
                let item = self.items.remove(index);
                item.view.set_attached(false);
                menu.removeItem(&item.item);
                if has_vendor(item.section) {
                    self.folded.push(item);
                }
            }
        }
        self.folded.retain(|item| has_vendor(item.section));

        for (index, section) in wanted.into_iter().enumerate() {
            let content = section.content(rows, today.as_ref(), now, disclosure, busy);
            let frame = rect(0.0, 0.0, WIDTH, content.height);
            if self
                .items
                .get(index)
                .is_some_and(|item| item.section == section)
            {
                let item = &self.items[index];
                // Notify AppKit of size changes to a custom item already in the
                // menu. Insert/remove handles the height of folded items.
                let mut frame = frame;
                frame.origin = item.view.frame().origin;
                if item.view.update(content, frame) {
                    menu.itemChanged(&item.item);
                }
                continue;
            }
            let item = if let Some(old_index) =
                self.items.iter().position(|item| item.section == section)
            {
                let item = self.items.remove(old_index);
                menu.removeItem(&item.item);
                item
            } else if let Some(old_index) =
                self.folded.iter().position(|item| item.section == section)
            {
                self.folded.swap_remove(old_index)
            } else {
                let view = QuotaView::new(mtm, frame, section.part(), self.interaction.clone());
                let item = NSMenuItem::new(mtm);
                item.setView(Some(&view));
                Item {
                    section,
                    item,
                    view,
                }
            };
            item.view.update(content, frame);
            item.view.set_attached(true);
            menu.insertItem_atIndex(&item.item, index as isize);
            self.items.insert(index, item);
        }
        self.update_columns(mtm, &gauges, now);
        self.update_launchers(mtm);
    }

    /// A terminal button on each vendor row that offers one, as a subview of
    /// that row so it folds away with it.
    fn update_launchers(&mut self, mtm: MainThreadMarker) {
        let shown: Vec<(Vendor, &QuotaView, f64)> = self
            .items
            .iter()
            .filter_map(|item| match item.section {
                Section::Vendor(vendor) => {
                    let content = item.view.ivars().foreground.ivars().content.borrow();
                    content.launch.map(|center| (vendor, &*item.view, center))
                }
                _ => None,
            })
            .collect();
        let held: Vec<Vendor> = shown
            .iter()
            .map(|(vendor, _, _)| *vendor)
            .chain(self.folded.iter().filter_map(|item| match item.section {
                Section::Vendor(vendor) => Some(vendor),
                _ => None,
            }))
            .collect();
        self.launchers.retain(|(vendor, view)| {
            if held.contains(vendor) {
                true
            } else {
                view.set_attached(false);
                view.removeFromSuperview();
                false
            }
        });
        for (vendor, view) in &self.launchers {
            if !shown.iter().any(|(shown, _, _)| shown == vendor) {
                view.set_attached(false);
            }
        }
        for (vendor, row, center) in shown {
            let frame = from_top(launch_frame(center), row.frame().size.height);
            let title = crate::launch::title(vendor);
            let content = Content {
                height: 22.0,
                tips: vec![(rect(0.0, 0.0, 24.0, 22.0), title.clone())],
                accessibility: title,
                ..Content::default()
            };
            let view = match self.launchers.iter().find(|(found, _)| *found == vendor) {
                Some((_, view)) => view.clone(),
                None => {
                    let view =
                        QuotaView::new(mtm, frame, Part::Launch(vendor), self.interaction.clone());
                    row.addSubview(&view);
                    self.launchers.push((vendor, view.clone()));
                    view
                }
            };
            view.update(content, frame);
            view.set_attached(true);
        }
    }

    fn update_columns(&mut self, mtm: MainThreadMarker, gauges: &[(&Row, Slot)], now: SystemTime) {
        self.columns.retain(|(vendor, view)| {
            if gauges.iter().any(|(row, _)| row.vendor == *vendor) {
                true
            } else {
                view.set_attached(false);
                view.removeFromSuperview();
                false
            }
        });
        let Some(parent) = self
            .items
            .first()
            .filter(|item| item.section == Section::Gauge)
        else {
            return;
        };
        let (strip, cells) = gauge_grid(gauges.len());
        for ((row, slot), cell) in gauges.iter().zip(cells) {
            let frame = from_top(rect(cell.x, cell.y, cell.width, cell.height), strip);
            let view = if let Some((_, view)) = self
                .columns
                .iter()
                .find(|(vendor, _)| *vendor == row.vendor)
            {
                view
            } else {
                let view = QuotaView::new(
                    mtm,
                    frame,
                    Part::Column(row.vendor),
                    self.interaction.clone(),
                );
                parent.view.addSubview(&view);
                view.set_attached(true);
                self.columns.push((row.vendor, view));
                &self.columns.last().unwrap().1
            };
            view.update(gauge(row, now, *slot, cell.width, cell.height), frame);
        }
    }
}

fn visible_gauges(rows: &[Row], now: SystemTime) -> Vec<(&Row, Slot)> {
    rows.iter()
        .filter_map(|row| icon::slot(row, now).map(|slot| (row, slot)))
        .collect()
}

pub(crate) fn refresh_title(
    running: bool,
    finished: Option<SystemTime>,
) -> Retained<NSMutableAttributedString> {
    let verb = if running { "Refreshing..." } else { "Refresh" };
    let regular = unsafe { NSFontWeightRegular };
    let leading = Style::prose(13.0, regular, Ink::Primary).attributed(verb, None);
    let title = NSMutableAttributedString::initWithAttributedString(
        NSMutableAttributedString::alloc(),
        &leading,
    );
    if let Some(finished) = finished {
        let text = format!("  Updated {}", timefmt::hhmm(unix_seconds(finished)));
        title.appendAttributedString(
            &Style::digits(12.0, regular, Ink::Tertiary).attributed(&text, None),
        );
    }
    title
}

/// Draw the custom menu content without presenting an NSMenu.
#[doc(hidden)]
pub fn preview_image(_: MainThreadMarker, rows: &[Row], now: SystemTime) -> Retained<NSImage> {
    preview(
        rows,
        now,
        &Preview {
            disclosure: Disclosure::All,
            ..Preview::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(vendor: Vendor, quota: Quota) -> Row {
        Row {
            vendor,
            last_good: Some(model::Reading {
                quota,
                read_at: UNIX_EPOCH,
            }),
            error: None,
        }
    }

    fn balance() -> Quota {
        Quota::Credits(model::Credits::prepaid_usd(301, true))
    }

    fn window(label: model::Label, left_pct: u8, resets: Reset, in_icon: bool) -> Window {
        Window {
            label,
            left_pct,
            resets,
            in_icon,
        }
    }

    fn claude_week(opus_resets: Reset) -> Quota {
        Quota::Pools {
            pools: vec![Pool {
                name: None,
                windows: vec![
                    window(model::Label::FiveHour, 72, Reset::At(10_800), true),
                    window(model::Label::Week, 41, Reset::At(600_000), true),
                    window(model::Label::Other("Opus".into()), 60, opus_resets, false),
                ],
            }],
            reset_credit: None,
            extra_credits: None,
        }
    }

    #[test]
    fn menu_a_model_on_the_week_clock_is_a_tick_not_a_row() {
        let ticked = vendor_content(
            &row(Vendor::Claude, claude_week(Reset::At(600_000))),
            UNIX_EPOCH,
            false,
        );
        let split = vendor_content(
            &row(Vendor::Claude, claude_week(Reset::At(700_000))),
            UNIX_EPOCH,
            false,
        );
        assert_eq!(split.height - ticked.height, 22.0, "one window row fewer");
        let ticks: Vec<&Vec<u8>> = ticked
            .graphics
            .iter()
            .filter_map(|graphic| match graphic {
                Graphic::Meter { ticks, .. } => Some(ticks),
                _ => None,
            })
            .collect();
        assert_eq!(ticks, [&vec![], &vec![60]]);
        let tip = ticked
            .tips
            .iter()
            .find(|(frame, _)| frame.origin.x == 74.0)
            .map(|(_, tip)| tip.as_str())
            .unwrap();
        assert!(
            tip.starts_with("All models: 41% left\nOpus: 60% left\nResets "),
            "{tip}"
        );
        assert!(ticked.accessibility.contains("Week 41%, Opus 60%"));
        assert!(split.accessibility.contains("Opus 60%"));
        assert!(split.tips.iter().all(|(frame, _)| frame.origin.x != 74.0));
    }

    #[test]
    fn menu_command_line_rows_get_a_terminal_button_clear_of_the_spinner() {
        let claude = vendor_content(&row(Vendor::Claude, plans()), UNIX_EPOCH, true);
        assert_eq!(claude.launch, Some(19.0));
        assert_eq!(spinner_x(&claude), 290.0);
        let button = launch_frame(19.0);
        assert!(290.0 + 5.5 < button.origin.x, "spinner overlaps the button");
        assert_eq!(button.origin.x + button.size.width, 324.0);

        let deepseek = vendor_content(&row(Vendor::DeepSeek, balance()), UNIX_EPOCH, true);
        assert_eq!(deepseek.launch, None);
        assert_eq!(spinner_x(&deepseek), 314.0);

        let api_key = vendor_content(&row(Vendor::Codex, Quota::NoPlanLimits), UNIX_EPOCH, false);
        assert_eq!(api_key.launch, Some(21.0));
        let text = api_key
            .text
            .iter()
            .find(|text| text.value == "API key, no plan limits")
            .unwrap();
        assert!(text.frame.origin.x + text.frame.size.width <= 294.0);
        assert_eq!(value_right(true, true), 280.0);
    }

    #[test]
    fn menu_the_today_line_names_each_vendors_count_in_its_tooltip() {
        let counts = |sessions, requests| model::Activity {
            sessions,
            more: false,
            requests,
        };
        let today = Today {
            sessions: 45,
            more: true,
            vendors: vec![
                (Vendor::Claude, counts(6, Some(65))),
                (
                    Vendor::Codex,
                    model::Activity {
                        more: true,
                        ..counts(25, None)
                    },
                ),
            ],
        };
        let content = today_content(&today);
        assert_eq!(content.height, TODAY_HEIGHT);
        let texts: Vec<&str> = content
            .text
            .iter()
            .map(|text| text.value.as_str())
            .collect();
        assert_eq!(texts, ["Sessions in the last 24h", "45+"]);
        assert_eq!(
            content.tips[0].1,
            "Claude: 6 sessions, 65 requests\nCodex: 25+ threads\nCounted on this Mac"
        );
        assert_eq!(
            content.accessibility,
            "Sessions in the last 24h, 45+. Claude: 6 sessions, 65 requests. Codex: 25+ threads"
        );
    }

    #[test]
    fn menu_an_unknown_reset_never_joins_the_week_meter() {
        let quota = claude_week(Reset::Unknown);
        let Quota::Pools { pools, .. } = &quota else {
            unreachable!()
        };
        assert!(!on_week_clock(&pools[0], &pools[0].windows[2]));
        let mut text = pools[0].clone();
        text.windows[1].resets = Reset::Text("Sat".into());
        text.windows[2].resets = Reset::Text("Sat".into());
        assert!(on_week_clock(&text, &text.windows[2]));
        assert!(
            !on_week_clock(&text, &text.windows[1]),
            "Week is never its own tick"
        );
    }

    fn plans() -> Quota {
        Quota::Pools {
            pools: vec![Pool {
                name: None,
                windows: vec![Window {
                    label: model::Label::FiveHour,
                    left_pct: 100,
                    resets: Reset::At(10_800),
                    in_icon: true,
                }],
            }],
            reset_credit: None,
            extra_credits: None,
        }
    }

    #[test]
    fn menu_disclosure_clears_a_selection_when_its_gauge_disappears() {
        use Disclosure::*;
        use Vendor::*;

        let installed = [row(Claude, plans()), row(Codex, plans())];
        let gauges = visible_gauges(&installed, UNIX_EPOCH);
        assert_eq!(
            reconcile_disclosure(Single(Claude), &gauges),
            Single(Claude)
        );

        let no_plan = [row(Claude, Quota::NoPlanLimits), row(Codex, plans())];
        for rows in [&installed[1..], &no_plan[..], &[][..]] {
            let gauges = visible_gauges(rows, UNIX_EPOCH);
            let collapsed = reconcile_disclosure(Single(Claude), &gauges);
            assert_eq!(collapsed, Collapsed);
            assert_eq!(reconcile_disclosure(All, &gauges), All);
            assert_eq!(
                disclosure_after_press(
                    collapsed,
                    Part::Column(Claude),
                    gauges.iter().map(|(row, _)| row.vendor)
                ),
                Collapsed,
            );
            assert_eq!(
                reconcile_disclosure(collapsed, &visible_gauges(&installed, UNIX_EPOCH)),
                Collapsed,
            );
        }

        assert_eq!(
            disclosure_after_press(Collapsed, Part::Column(Claude), [Claude, Codex].into_iter()),
            Single(Claude)
        );
    }

    #[test]
    fn menu_gauge_help_describes_what_pressing_the_gauge_will_do() {
        use Disclosure::*;
        use Vendor::*;

        for keeps_detail_visible in [false, true] {
            assert_eq!(
                gauge_help(All, Claude, keeps_detail_visible),
                "Press to show only this vendor’s details.",
            );
            for disclosure in [Collapsed, Single(Codex)] {
                assert_eq!(
                    gauge_help(disclosure, Claude, keeps_detail_visible),
                    "Press to show this vendor’s details.",
                );
            }
        }
        assert_eq!(
            gauge_help(Single(Claude), Claude, false),
            "Press to hide this vendor’s details."
        );
        assert_eq!(
            gauge_help(Single(Claude), Claude, true),
            "Press to stop showing only this vendor."
        );
    }

    #[test]
    fn menu_disclosure_layout_preserves_required_sections_and_order() {
        autoreleasepool(|_| {
            use Part::*;
            use Vendor::*;

            let mut failed = row(Codex, plans());
            failed.error = Some(ProbeError::Failed("test error".into()));
            let rows = [
                row(Claude, plans()),
                failed,
                row(Antigravity, Quota::NoPlanLimits),
                row(DeepSeek, balance()),
            ];
            let columns = [Column(Claude), Column(Codex), Column(DeepSeek)];
            let mut heights = Vec::new();
            for (disclosure, details) in [
                (
                    Disclosure::Collapsed,
                    vec![Detail(Codex), Detail(Antigravity)],
                ),
                (
                    Disclosure::Single(Claude),
                    vec![Detail(Claude), Detail(Codex), Detail(Antigravity)],
                ),
                (
                    Disclosure::All,
                    vec![
                        Detail(Claude),
                        Detail(Codex),
                        Detail(Antigravity),
                        Detail(DeepSeek),
                    ],
                ),
            ] {
                let state = Preview {
                    disclosure,
                    ..Preview::default()
                };
                let (size, parts) = preview_layout(&rows, UNIX_EPOCH, &state);
                assert_eq!(
                    parts.iter().map(|(part, _)| *part).collect::<Vec<_>>(),
                    [columns.as_slice(), &details, &[Toggle]].concat(),
                );
                assert_eq!(size.width, 336.0);
                assert_eq!(parts[0].1, rect(12.0, 0.0, 104.0, 116.0));
                assert_eq!(parts[1].1, rect(116.0, 0.0, 104.0, 116.0));
                assert_eq!(parts[2].1, rect(220.0, 0.0, 104.0, 116.0));
                let mut top = 116.0;
                for (_, frame) in &parts[3..] {
                    assert_eq!(frame.origin, NSPoint::new(0.0, top));
                    assert_eq!(frame.size.width, 336.0);
                    top += frame.size.height;
                }
                assert_eq!(parts.last().unwrap().1, rect(0.0, top - 28.0, 336.0, 28.0));
                assert_eq!(size.height, top);
                heights.push(top);
            }
            assert!(heights[0] < heights[1] && heights[1] < heights[2]);
            let (size, parts) = preview_layout(&[], UNIX_EPOCH, &Preview::default());
            assert_eq!(parts, [(Empty, NSRect::new(NSPoint::ZERO, size))]);

            let (_, parts) = preview_layout(
                &[row(Codex, Quota::NoPlanLimits)],
                UNIX_EPOCH,
                &Preview::default(),
            );
            assert_eq!(parts[0].0, Detail(Codex));
            assert_eq!(parts[0].1.origin.y, 0.0);
            assert_eq!(parts[1].0, Toggle);
        });
    }

    #[test]
    fn menu_capsule_insets_clear_the_dividers() {
        assert_eq!(
            capsule_frame(Part::Column(Vendor::Claude), 78.0, 116.0),
            Some(rect(3.0, 3.0, 72.0, 110.0))
        );
        assert_eq!(
            capsule_frame(Part::Detail(Vendor::Claude), 336.0, 83.0),
            Some(rect(6.0, 3.0, 324.0, 77.0))
        );
        assert_eq!(
            capsule_frame(Part::Toggle, 336.0, 28.0),
            Some(rect(6.0, 2.0, 324.0, 24.0))
        );
    }

    fn raster(image: &NSImage, dark: bool) -> Retained<NSBitmapImageRep> {
        let size = image.size();
        let bitmap = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                size.width as isize,
                size.height as isize,
                8, 4, true, false, NSCalibratedRGBColorSpace, 0, 0,
            )
        }.unwrap();
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
        let appearance = NSAppearance::appearanceNamed(unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        })
        .unwrap();
        let draw = block2::RcBlock::new(|| {
            let frame = NSRect::new(NSPoint::ZERO, size);
            NSGraphicsContext::saveGraphicsState_class();
            NSGraphicsContext::setCurrentContext(Some(&context));
            NSRectFillUsingOperation(frame, NSCompositingOperation::Clear);
            image.drawInRect(frame);
            NSGraphicsContext::restoreGraphicsState_class();
        });
        appearance.performAsCurrentDrawingAppearance(&draw);
        bitmap
    }

    #[test]
    fn menu_preview_uses_current_appearance_and_dims_graphics_only() {
        autoreleasepool(|_| {
            let rows = [
                row(Vendor::Claude, plans()),
                row(Vendor::DeepSeek, balance()),
            ];
            let state = Preview::default();
            let idle = preview(&rows, UNIX_EPOCH, &state);
            let focused = preview(
                &rows,
                UNIX_EPOCH,
                &Preview {
                    hovered: Some(Vendor::Claude),
                    ..state
                },
            );

            for dark in [false, true] {
                let idle = raster(&idle, dark);
                let focused = raster(&focused, dark);
                // Both images also draw the text beneath the same orb.
                let orb = idle.colorAtX_y(246, 30).unwrap();
                let dimmed = focused.colorAtX_y(246, 30).unwrap();
                assert!((orb.alphaComponent() - 0.95).abs() < 0.01);
                assert!((dimmed.alphaComponent() / orb.alphaComponent() - 0.70).abs() < 0.01);
                let mut text_visible = false;
                for y in 58..74 {
                    for x in 227..265 {
                        let text = idle.colorAtX_y(x, y).unwrap();
                        text_visible |= text.alphaComponent() > 0.0;
                        assert_eq!(text, focused.colorAtX_y(x, y).unwrap());
                    }
                }
                assert!(text_visible);
                let color = orb
                    .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                    .unwrap();
                let expected_blue = if dark { 255 } else { 235 };
                assert!((color.blueComponent() - f64::from(expected_blue) / 255.0).abs() < 0.025);
                assert_eq!(focused.colorAtX_y(14, 20).unwrap().alphaComponent(), 0.0);
                assert!(focused.colorAtX_y(18, 20).unwrap().alphaComponent() > 0.0);
            }
        });
    }

    #[test]
    fn menu_column_edges_and_empty_strip() {
        assert!(gauge_columns(0).is_empty());
        assert_eq!(gauge_columns(1), [(12.0, 312.0)]);
        assert_eq!(
            gauge_columns(3),
            [(12.0, 104.0), (116.0, 104.0), (220.0, 104.0)]
        );
        assert_eq!(
            gauge_columns(4),
            [(12.0, 78.0), (90.0, 78.0), (168.0, 78.0), (246.0, 78.0)]
        );
    }

    #[test]
    fn menu_divider_is_one_backing_pixel_even_with_a_fractional_origin() {
        for scale in [1, 2] {
            autoreleasepool(|_| {
                let bitmap = unsafe {
                    NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                        NSBitmapImageRep::alloc(),
                        std::ptr::null_mut(),
                        336 * scale,
                        12 * scale,
                        8, 4, true, false, NSCalibratedRGBColorSpace, 0, 0,
                    )
                }.unwrap();
                let context =
                    NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
                NSGraphicsContext::saveGraphicsState_class();
                NSGraphicsContext::setCurrentContext(Some(&context));
                NSRectFillUsingOperation(
                    rect(0.0, 0.0, (336 * scale) as f64, (12 * scale) as f64),
                    NSCompositingOperation::Clear,
                );
                let transform = NSAffineTransform::transform();
                transform.scaleBy(scale as f64);
                transform.translateXBy_yBy(0.0, 2.25);
                transform.concat();
                draw_divider();
                NSGraphicsContext::restoreGraphicsState_class();

                let visible_rows = |x| {
                    (0..12 * scale)
                        .filter(|y| bitmap.colorAtX_y(x, *y).unwrap().alphaComponent() > 0.0)
                        .count()
                };
                assert_eq!(visible_rows(30 * scale), 1, "{scale}x divider");
                assert_eq!(visible_rows(8 * scale), 0, "{scale}x inset");
            });
        }
    }

    #[test]
    fn menu_gauge_threshold_and_value_text() {
        assert_eq!(gauge_fill_height(0), 0.0);
        assert_eq!(gauge_fill_height(1), 5.5);
        assert_eq!(gauge_fill_height(11), 5.5);
        assert_eq!(gauge_fill_height(12), 5.28);
        assert_eq!(gauge_fill_height(100), 44.0);
        assert_eq!(value_text(0), "Used up");
        assert_eq!(value_text(97), "97%");
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn menu_capped_credit_tooltip_and_accessibility_name_the_exact_state() {
        let credits = model::Credits {
            remaining_cents: 3150,
            limit_cents: Some(5000),
            currency: model::Currency::Usd,
            available: true,
            resets: Reset::At(1_797_174_000),
            kind: model::CreditKind::UsageCredits,
        };
        let content = vendor_content(
            &row(Vendor::OpenCode, Quota::Credits(credits)),
            UNIX_EPOCH,
            false,
        );
        let tip = content
            .tips
            .iter()
            .map(|(_, tip)| tip)
            .find(|tip| tip.starts_with("$31.50 of $50.00 left"))
            .expect("the exact state is a tooltip");
        assert!(tip.contains(". Resets "), "{tip}");
        assert!(content.accessibility.contains("$31.50 of $50.00 left"));
    }

    #[test]
    fn menu_capped_credit_gauge_says_used_up_and_reds_a_low_credit_above_fourteen() {
        let used_up = row(
            Vendor::OpenCode,
            Quota::Credits(model::Credits {
                remaining_cents: 0,
                limit_cents: Some(5000),
                currency: model::Currency::Usd,
                available: true,
                resets: Reset::Unknown,
                kind: model::CreditKind::UsageCredits,
            }),
        );
        let content = gauge(&used_up, UNIX_EPOCH, Slot::Bar(0), 78.0, 112.0);
        assert!(content.text.iter().any(|text| text.value == "Used up"));
        assert!(!content
            .graphics
            .iter()
            .any(|graphic| matches!(graphic, Graphic::Gauge { red: true, .. })));

        let low = row(
            Vendor::OpenCode,
            Quota::Credits(model::Credits {
                remaining_cents: 80,
                limit_cents: Some(200),
                currency: model::Currency::Usd,
                available: true,
                resets: Reset::Unknown,
                kind: model::CreditKind::UsageCredits,
            }),
        );
        let content = gauge(&low, UNIX_EPOCH, Slot::Bar(40), 78.0, 112.0);
        assert!(content.text.iter().any(|text| text.value == "$0.80"));
        assert!(content
            .graphics
            .iter()
            .any(|graphic| matches!(graphic, Graphic::Gauge { red: true, .. })));
    }

    #[test]
    fn menu_a_stale_credit_number_is_tertiary_even_when_it_is_low() {
        let low_capped = model::Credits {
            remaining_cents: 50,
            limit_cents: Some(300),
            currency: model::Currency::Usd,
            available: true,
            resets: Reset::Unknown,
            kind: model::CreditKind::UsageCredits,
        };
        for stale in [
            row(Vendor::DeepSeek, balance()),
            row(Vendor::OpenCode, Quota::Credits(low_capped)),
        ] {
            let content = gauge(&stale, UNIX_EPOCH, Slot::Stub, 78.0, 112.0);
            let number = content.text.first().expect("the number");
            assert!(number.style.ink == Ink::Tertiary, "{}", number.value);
        }
    }

    #[test]
    fn menu_an_uncapped_credit_on_a_gradient_vendor_draws_the_solid_orb() {
        autoreleasepool(|_| {
            let rows = [row(Vendor::Antigravity, balance())];
            for dark in [false, true] {
                let image = preview(&rows, UNIX_EPOCH, &Preview::default());
                let pixel = raster(&image, dark)
                    .colorAtX_y(168, 30)
                    .unwrap()
                    .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                    .unwrap();
                let palette::Rgb(red, green, blue) = palette::accent(Vendor::Antigravity, dark);
                for (got, want) in [
                    (pixel.redComponent(), red),
                    (pixel.greenComponent(), green),
                    (pixel.blueComponent(), blue),
                ] {
                    assert!(
                        (got * 255.0 - f64::from(want)).abs() <= 3.0,
                        "{dark}: {got} against {want}"
                    );
                }
                assert!((pixel.alphaComponent() - ORB_ALPHA).abs() < 0.01);
            }
        });
    }

    #[test]
    fn menu_a_credit_detail_row_says_unavailable() {
        let capped = model::Credits {
            remaining_cents: 3150,
            limit_cents: Some(5000),
            currency: model::Currency::Usd,
            available: false,
            resets: Reset::Unknown,
            kind: model::CreditKind::UsageCredits,
        };
        let content = vendor_content(
            &row(Vendor::OpenCode, Quota::Credits(capped)),
            UNIX_EPOCH,
            false,
        );
        assert!(
            content.accessibility.ends_with(", unavailable"),
            "{}",
            content.accessibility
        );
        let uncapped = model::Credits::prepaid_usd(301, false);
        let content = vendor_content(
            &row(Vendor::DeepSeek, Quota::Credits(uncapped)),
            UNIX_EPOCH,
            false,
        );
        assert!(
            content.accessibility.ends_with(", unavailable"),
            "{}",
            content.accessibility
        );
        let content = vendor_content(&row(Vendor::DeepSeek, balance()), UNIX_EPOCH, false);
        assert!(
            !content.accessibility.contains("unavailable"),
            "{}",
            content.accessibility
        );
    }

    #[test]
    fn menu_extra_credits_sit_below_the_reset_credit_line() {
        let quota = Quota::Pools {
            pools: vec![Pool {
                name: None,
                windows: vec![Window {
                    label: model::Label::FiveHour,
                    left_pct: 80,
                    resets: Reset::Unknown,
                    in_icon: true,
                }],
            }],
            reset_credit: Some(model::ResetCredit {
                count: 1,
                expires_at: None,
            }),
            extra_credits: Some(model::Credits::prepaid_usd(50, true)),
        };
        let content = vendor_content(&row(Vendor::Claude, quota), UNIX_EPOCH, false);
        let reset = content
            .text
            .iter()
            .find(|text| text.value.starts_with("1 free reset"))
            .expect("the reset credit line");
        let note = content
            .text
            .iter()
            .find(|text| text.value.starts_with("Prepaid:"))
            .expect("the extra credit line");
        assert!(note.frame.origin.y > reset.frame.origin.y);
        assert!(content.accessibility.contains("Prepaid: $0.50 left"));
    }

    #[test]
    fn gauge_grid_rows_of_four() {
        assert_eq!(gauge_grid(0), (0.0, Vec::new()));

        for n in 1..=4 {
            let (height, cells) = gauge_grid(n);
            assert_eq!(height, GAUGE_HEIGHT);
            let want: Vec<GaugeCell> = gauge_columns(n)
                .into_iter()
                .map(|(x, width)| GaugeCell {
                    x,
                    y: 0.0,
                    width,
                    height: 116.0,
                })
                .collect();
            assert_eq!(cells, want, "{n}");
        }

        // Two rows: four cells, then the remainder centred.
        for (n, second) in [
            (5, vec![129.0]),
            (6, vec![90.0, 168.0]),
            (7, vec![51.0, 129.0, 207.0]),
            (8, vec![12.0, 90.0, 168.0, 246.0]),
        ] {
            let (height, cells) = gauge_grid(n);
            assert!(close(height, 228.0), "{n}: {height}");
            assert_eq!(cells.len(), n);
            for (i, cell) in cells[..4].iter().enumerate() {
                assert!(close(cell.x, 12.0 + i as f64 * 78.0), "{n}: {i} {cell:?}");
                assert!(close(cell.y, 0.0) && close(cell.width, 78.0) && close(cell.height, 112.0));
            }
            for (i, cell) in cells[4..].iter().enumerate() {
                assert!(close(cell.x, second[i]), "{n}: {i} {cell:?}");
                assert!(
                    close(cell.y, 116.0) && close(cell.width, 78.0) && close(cell.height, 112.0)
                );
            }
        }

        // Three rows: height grows by 116 per extra row.
        let (height, cells) = gauge_grid(9);
        assert!(close(height, 344.0), "{height}");
        assert!(close(cells[8].y, 232.0) && close(cells[8].height, 112.0));
    }
}
