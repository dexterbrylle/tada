use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use objc2::rc::{autoreleasepool, Retained, Weak};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{
    NSAffineTransform, NSArray, NSAttributedString, NSDictionary, NSMutableAttributedString,
    NSPoint, NSRect, NSSize, NSString,
};

use crate::icon::{self, Slot};
use crate::model::{self, ProbeError, Quota, Reset, Row, Vendor, Window};
use crate::timefmt;

const WIDTH: f64 = 336.0;
const INSET: f64 = 16.0;
const INNER: f64 = 304.0;
const GAUGE_VALUE_TOP: f64 = 8.0 + 44.0 + 6.0;
const GAUGE_VALUE_HEIGHT: f64 = 16.0;
const GAUGE_CAPTION_TOP: f64 = GAUGE_VALUE_TOP + GAUGE_VALUE_HEIGHT + 2.0;
const GAUGE_CAPTION_HEIGHT: f64 = 15.0;
const GAUGE_HEIGHT: f64 = GAUGE_CAPTION_TOP + GAUGE_CAPTION_HEIGHT + 11.0;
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
    pub disclosure: model::Disclosure,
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
}

/// Size of the custom menu content and the frame of every visible part, in
/// points, with a top-left origin.
pub fn preview_layout(
    rows: &[Row],
    now: SystemTime,
    preview: &Preview,
) -> (NSSize, Vec<(Part, NSRect)>) {
    let _ = (rows, now, preview);
    todo!()
}

/// Draws the same content as the live menu, with no background. Works on any
/// thread, like [`icon::image`].
pub fn preview(rows: &[Row], now: SystemTime, preview: &Preview) -> Retained<NSImage> {
    let _ = (rows, now, preview);
    todo!()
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
    Orange,
}

impl Ink {
    fn color(self) -> Retained<NSColor> {
        match self {
            Self::Primary => NSColor::labelColor(),
            Self::Secondary => NSColor::secondaryLabelColor(),
            Self::Tertiary => NSColor::tertiaryLabelColor(),
            Self::Orange => NSColor::systemOrangeColor(),
        }
    }

    fn quota(pct: u8) -> Self {
        if model::is_low_pct(pct) {
            Self::Orange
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

fn well(frame: NSRect, radius: f64, portion: NSRect, ink: Ink, alpha: f64) {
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

    if portion.size.width > 0.0 && portion.size.height > 0.0 {
        let opacity = if matches!(ink, Ink::Primary) {
            0.92
        } else {
            1.0
        };
        fill(
            portion,
            radius,
            &ink.color().colorWithAlphaComponent(opacity * alpha),
        );
    }
    NSGraphicsContext::restoreGraphicsState_class();
}

#[derive(PartialEq)]
enum Graphic {
    Meter { top: f64, pct: u8, alpha: f64 },
    Gauge { width: f64, slot: Slot, alpha: f64 },
}

impl Graphic {
    fn draw(&self, height: f64) {
        match *self {
            Self::Meter { top, pct, alpha } => {
                let frame = align_to_pixels(from_top(rect(74.0, top + 7.0, 104.0, 6.0), height));
                let portion = rect(
                    frame.origin.x,
                    frame.origin.y,
                    104.0 * f64::from(pct.min(100)) / 100.0,
                    6.0,
                );
                well(frame, 3.0, portion, Ink::quota(pct), alpha);
            }
            Self::Gauge { width, slot, alpha } => {
                let center = width / 2.0;
                let field = from_top(rect(center - 6.0, 8.0, 12.0, 44.0), height);
                match slot {
                    Slot::Bar(pct) => well(
                        field,
                        6.0,
                        rect(field.origin.x, field.origin.y, 12.0, gauge_fill_height(pct)),
                        Ink::quota(pct),
                        alpha,
                    ),
                    Slot::Stub => fill(
                        rect(field.origin.x, field.origin.y, 12.0, 9.0),
                        4.5,
                        &NSColor::tertiaryLabelColor(),
                    ),
                    Slot::Dot => {
                        Ink::Primary
                            .color()
                            .colorWithAlphaComponent(alpha)
                            .setFill();
                        NSBezierPath::bezierPathWithOvalInRect(from_top(
                            rect(center - 7.5, 22.5, 15.0, 15.0),
                            height,
                        ))
                        .fill();
                    }
                    Slot::Ring => {
                        let ring = NSBezierPath::bezierPathWithOvalInRect(from_top(
                            rect(center - 6.75, 23.25, 13.5, 13.5),
                            height,
                        ));
                        Ink::Orange
                            .color()
                            .colorWithAlphaComponent(alpha)
                            .setStroke();
                        ring.setLineWidth(2.5);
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
    divider: bool,
    spinner_top: Option<f64>,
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

    fn draw(&self) {
        for graphic in &self.graphics {
            graphic.draw(self.height);
        }
        for text in &self.text {
            text.draw(self.height);
        }
        if self.divider {
            NSColor::separatorColor().setFill();
            let mut line = align_to_pixels(rect(INSET, 0.0, INNER, pixel_height()));
            if line.origin.y < -1e-6 {
                // The nearest backing row would straddle the view's edge.
                line.origin.y += line.size.height;
            }
            NSBezierPath::fillRect(line);
        }
    }
}

fn gauge(row: &Row, now: SystemTime, slot: Slot, width: f64) -> Content {
    let mut content = Content {
        height: GAUGE_HEIGHT,
        ..Content::default()
    };
    let value = match row.last_good.as_ref().map(|reading| &reading.quota) {
        Some(Quota::Balance { cents, .. }) => model::balance_text(*cents),
        Some(quota) => {
            model::vendor_value(quota).map_or_else(|| "–".into(), |pct| format!("{pct}%"))
        }
        None => "–".into(),
    };
    let ink = match slot {
        Slot::Stub | Slot::Bar(0) => Ink::Tertiary,
        Slot::Bar(pct) => Ink::quota(pct),
        Slot::Dot => Ink::Primary,
        Slot::Ring => Ink::Orange,
    };
    let alpha = if row.error.is_some() { 0.46 } else { 1.0 };
    let value_alpha = if slot == Slot::Stub { 1.0 } else { alpha };
    content.graphics.push(Graphic::Gauge { width, slot, alpha });
    content.text(
        value,
        rect(0.0, GAUGE_VALUE_TOP, width, GAUGE_VALUE_HEIGHT),
        Style::digits(13.0, unsafe { NSFontWeightSemibold }, ink).dimmed(value_alpha),
        NSTextAlignment::Center,
    );
    content.text(
        row.vendor.name(),
        rect(0.0, GAUGE_CAPTION_TOP, width, GAUGE_CAPTION_HEIGHT),
        Style::prose(12.0, unsafe { NSFontWeightRegular }, Ink::Secondary),
        NSTextAlignment::Center,
    );
    content.accessibility = model::accessibility_label(std::slice::from_ref(row), now);
    content
}

fn window_row(content: &mut Content, window: &Window, top: f64, now: i64, alpha: f64) {
    let regular = unsafe { NSFontWeightRegular };
    let medium = unsafe { NSFontWeightMedium };
    let label = window.label.text();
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
        top,
        pct: window.left_pct,
        alpha,
    });
    let value_style = if window.left_pct == 0 {
        Style::prose(12.0, regular, Ink::Tertiary)
    } else {
        Style::digits(12.5, medium, Ink::quota(window.left_pct))
    };
    let value = value_text(window.left_pct);
    content.text(
        &value,
        rect(188.0, top, 54.0, 20.0),
        value_style.dimmed(alpha),
        NSTextAlignment::Right,
    );
    let reset = timefmt::reset_text(&window.resets, now);
    let reset_frame = rect(252.0, top, 68.0, 20.0);
    let reset_fits = content
        .text(
            &reset,
            reset_frame,
            Style::digits(12.0, regular, Ink::Secondary).dimmed(alpha),
            NSTextAlignment::Right,
        )
        .fits();
    let tip = match &window.resets {
        Reset::Text(text) if !reset_fits => Some(text.clone()),
        Reset::At(_) => timefmt::reset_tooltip(&window.resets),
        _ => None,
    };
    if let Some(tip) = tip {
        content.tips.push((reset_frame, tip));
    }
    content
        .accessibility
        .push_str(&format!(", {label} {value}"));
    if !reset.is_empty() {
        content.accessibility.push_str(&format!(", resets {reset}"));
    }
}

fn vendor_content(row: &Row, now: SystemTime, spinning: bool) -> Content {
    let regular = unsafe { NSFontWeightRegular };
    let medium = unsafe { NSFontWeightMedium };
    let semibold = unsafe { NSFontWeightSemibold };
    let name = row.vendor.name();
    let quota = row.last_good.as_ref().map(|reading| &reading.quota);
    let title_height = if matches!(quota, Some(Quota::Balance { .. } | Quota::NoPlanLimits)) {
        22.0
    } else {
        18.0
    };
    let mut content = Content {
        accessibility: name.into(),
        divider: true,
        spinner_top: spinning.then_some(10.0 + title_height / 2.0),
        ..Content::default()
    };
    content.prose(
        name,
        10.0,
        title_height,
        Style::prose(13.5, semibold, Ink::Primary),
    );
    let alpha = if row.error.is_some() { 0.46 } else { 1.0 };
    let mut top = 10.0 + title_height;
    match quota {
        Some(Quota::Pools {
            pools,
            reset_credit,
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
                for (index, window) in pool.windows.iter().enumerate() {
                    if index > 0 {
                        top += 2.0;
                    }
                    window_row(&mut content, window, top, unix_seconds(now), alpha);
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
        }
        Some(Quota::Balance { cents, available }) => {
            let ink = if model::is_low_balance(*cents, *available) {
                Ink::Orange
            } else {
                Ink::Primary
            };
            let value = format!("{} left", model::balance_text(*cents));
            let right = if spinning { 298.0 } else { 320.0 };
            content.text(
                &value,
                rect(100.0, 10.0, right - 100.0, 22.0),
                Style::digits(13.0, medium, ink).dimmed(alpha),
                NSTextAlignment::Right,
            );
            content.accessibility.push_str(&format!(", {value}"));
        }
        Some(Quota::NoPlanLimits) => {
            let value = "API key, no plan limits";
            let right = if spinning { 298.0 } else { 320.0 };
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

#[derive(Default)]
struct Hover {
    active: Cell<Option<Vendor>>,
    views: RefCell<Vec<(Vendor, Weak<QuotaView>)>>,
}

impl Hover {
    fn set(&self, vendor: Option<Vendor>) {
        let previous = self.active.replace(vendor);
        if previous != vendor {
            let mut redraw = Vec::new();
            self.views.borrow_mut().retain(|(key, view)| {
                let Some(view) = view.load() else {
                    return false;
                };
                if Some(*key) == previous || Some(*key) == vendor {
                    redraw.push(view);
                }
                true
            });
            for view in redraw {
                view.setNeedsDisplay(true);
            }
        }
    }
}

fn draw_spinner(y: f64, phase: u8) {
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
        path.moveToPoint(NSPoint::new(314.0 + 3.0 * dx, y + 3.0 * dy));
        path.lineToPoint(NSPoint::new(314.0 + 5.5 * dx, y + 5.5 * dy));
        path.stroke();
        path.removeAllPoints();
    }
}

struct ViewState {
    content: RefCell<Rc<Content>>,
    tips: RefCell<Vec<Retained<NSString>>>,
    hover: Option<(Rc<Hover>, Vendor)>,
    spinner_phase: Cell<u8>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ViewState]
    struct QuotaView;

    impl QuotaView {
        #[unsafe(method(allowsVibrancy))]
        fn allows_vibrancy(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            autoreleasepool(|_| {
            if let Some((hover, vendor)) = &self.ivars().hover {
                if hover.active.get() == Some(*vendor) {
                    fill(self.bounds(), 8.0, &NSColor::quaternaryLabelColor().colorWithAlphaComponent(0.3));
                }
            }
            let content = Rc::clone(&self.ivars().content.borrow());
            content.draw();
            if let Some(top) = content.spinner_top {
                draw_spinner(content.height - top, self.ivars().spinner_phase.get());
            }
            });
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _: &NSEvent) {
            if let Some((hover, vendor)) = &self.ivars().hover {
                hover.set(Some(*vendor));
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _: &NSEvent) {
            if let Some((hover, vendor)) = &self.ivars().hover {
                if hover.active.get() == Some(*vendor) {
                    hover.set(None);
                }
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
        hover: Option<(Rc<Hover>, Vendor)>,
    ) -> Retained<Self> {
        let state = ViewState {
            content: RefCell::default(),
            tips: RefCell::default(),
            hover,
            spinner_phase: Cell::new(0),
        };
        let view: Retained<Self> =
            unsafe { msg_send![super(Self::alloc(mtm).set_ivars(state)), initWithFrame: frame] };
        if let Some((hover, vendor)) = &view.ivars().hover {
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
            let mut views = hover.views.borrow_mut();
            views.retain(|(_, view)| view.load().is_some());
            views.push((*vendor, Weak::new(&view)));
        }
        view
    }

    fn update(&self, content: Content, width: f64) {
        if **self.ivars().content.borrow() == content {
            return;
        }
        let content = Rc::new(content);
        self.ivars().content.replace(content.clone());
        let size = NSSize::new(width, content.height);
        if self.frame().size != size {
            self.setFrameSize(size);
        }
        self.removeAllToolTips();
        self.ivars().tips.replace(
            content
                .tips
                .iter()
                .map(|(_, tip)| NSString::from_str(tip))
                .collect(),
        );
        for (index, (frame, _)) in content.tips.iter().enumerate() {
            unsafe {
                self.addToolTipRect_owner_userData(
                    from_top(*frame, size.height),
                    self,
                    index as *mut c_void,
                );
            }
        }
        self.setAccessibilityElement(!content.accessibility.is_empty());
        if !content.accessibility.is_empty() {
            self.setAccessibilityRole(Some(unsafe { NSAccessibilityStaticTextRole }));
            let label = NSString::from_str(&content.accessibility);
            self.setAccessibilityLabel(Some(&label));
        }
        self.setNeedsDisplay(true);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Gauge,
    Vendor(Vendor),
    Empty,
}

struct Item {
    section: Section,
    item: Retained<NSMenuItem>,
    view: Retained<QuotaView>,
}

pub(crate) struct MenuContent {
    hover: Rc<Hover>,
    items: Vec<Item>,
    columns: Vec<(Vendor, Retained<QuotaView>)>,
}

impl MenuContent {
    pub(crate) fn new() -> Self {
        Self {
            hover: Rc::default(),
            items: Vec::new(),
            columns: Vec::new(),
        }
    }

    pub(crate) fn clear_hover(&self) {
        self.hover.set(None);
    }

    pub(crate) fn advance_spinner(&self, vendor: Vendor) {
        if let Some(item) = self
            .items
            .iter()
            .find(|item| item.section == Section::Vendor(vendor))
        {
            let phase = &item.view.ivars().spinner_phase;
            phase.set((phase.get() + 1) % 8);
            item.view.setNeedsDisplay(true);
        }
    }

    pub(crate) fn update(
        &mut self,
        mtm: MainThreadMarker,
        menu: &NSMenu,
        rows: &[Row],
        now: SystemTime,
        busy: Option<Vendor>,
    ) {
        let gauges = visible_gauges(rows, now);
        let mut sections = Vec::new();
        if !gauges.is_empty() {
            sections.push(Section::Gauge);
        }
        sections.extend(rows.iter().map(|row| Section::Vendor(row.vendor)));
        if rows.is_empty() {
            sections.push(Section::Empty);
        }
        self.items.retain(|item| {
            if sections.contains(&item.section) {
                true
            } else {
                if matches!(item.section, Section::Vendor(vendor) if self.hover.active.get() == Some(vendor)) {
                    self.hover.set(None);
                }
                menu.removeItem(&item.item);
                false
            }
        });
        for (index, section) in sections.into_iter().enumerate() {
            let new = self.items.get(index).map(|item| item.section) != Some(section);
            if !new && matches!(section, Section::Gauge | Section::Empty) {
                continue;
            }
            let content = match section {
                Section::Gauge => Content {
                    height: GAUGE_HEIGHT,
                    divider: true,
                    ..Content::default()
                },
                Section::Vendor(vendor) => vendor_content(
                    rows.iter().find(|row| row.vendor == vendor).unwrap(),
                    now,
                    busy == Some(vendor),
                ),
                Section::Empty => empty_content(),
            };
            if new {
                let hover = match section {
                    Section::Vendor(vendor) => Some((self.hover.clone(), vendor)),
                    _ => None,
                };
                let view = QuotaView::new(mtm, rect(0.0, 0.0, WIDTH, content.height), hover);
                let item = NSMenuItem::new(mtm);
                view.update(content, WIDTH);
                item.setView(Some(&view));
                menu.insertItem_atIndex(&item, index as isize);
                self.items.insert(
                    index,
                    Item {
                        section,
                        item,
                        view,
                    },
                );
            } else {
                let item = &self.items[index];
                // A custom item tracks its view's frame changes during menu tracking.
                item.view.update(content, WIDTH);
            }
        }
        self.update_columns(mtm, &gauges, now);
    }

    fn update_columns(&mut self, mtm: MainThreadMarker, gauges: &[(&Row, Slot)], now: SystemTime) {
        let same_columns = self.columns.len() == gauges.len()
            && self
                .columns
                .iter()
                .zip(gauges)
                .all(|((vendor, _), (row, _))| *vendor == row.vendor);
        self.columns.retain(|(vendor, view)| {
            if gauges.iter().any(|(row, _)| row.vendor == *vendor) {
                true
            } else {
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
        for ((row, slot), (x, width)) in gauges.iter().zip(gauge_columns(gauges.len())) {
            let frame = rect(x, 0.0, width, GAUGE_HEIGHT);
            let view = if let Some((_, view)) = self
                .columns
                .iter()
                .find(|(vendor, _)| *vendor == row.vendor)
            {
                view
            } else {
                let view = QuotaView::new(mtm, frame, Some((self.hover.clone(), row.vendor)));
                self.columns.push((row.vendor, view));
                &self.columns.last().unwrap().1
            };
            if view.frame() != frame {
                view.setFrame(frame);
            }
            view.update(gauge(row, now, *slot, width), width);
        }
        if !same_columns {
            self.columns
                .sort_by_key(|(vendor, _)| Vendor::ALL.iter().position(|entry| entry == vendor));
            let views: Vec<&NSView> = self.columns.iter().map(|(_, view)| &***view).collect();
            parent.view.setSubviews(&NSArray::from_slice(&views));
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
pub fn preview_image(mtm: MainThreadMarker, rows: &[Row], now: SystemTime) -> Retained<NSImage> {
    let gauges = visible_gauges(rows, now);
    let mut views = Vec::new();
    let mut height = 0.0;
    if !gauges.is_empty() {
        height += GAUGE_HEIGHT;
        let strip = Content {
            height: GAUGE_HEIGHT,
            divider: true,
            ..Content::default()
        };
        views.push((0.0, height, WIDTH, strip));
        for ((row, slot), (x, width)) in gauges.iter().zip(gauge_columns(gauges.len())) {
            views.push((x, height, width, gauge(row, now, *slot, width)));
        }
    }
    if rows.is_empty() {
        let content = empty_content();
        height += content.height;
        views.push((0.0, height, WIDTH, content));
    }
    for row in rows {
        let content = vendor_content(row, now, false);
        height += content.height;
        views.push((0.0, height, WIDTH, content));
    }
    let views: Vec<_> = views
        .into_iter()
        .map(|(x, bottom, width, content)| {
            let view = QuotaView::new(mtm, rect(0.0, 0.0, width, content.height), None);
            view.update(content, width);
            (x, height - bottom, view)
        })
        .collect();
    let draw = block2::RcBlock::new(move |_: NSRect| {
        for (x, y, view) in &views {
            NSGraphicsContext::saveGraphicsState_class();
            let translation = NSAffineTransform::transform();
            translation.translateXBy_yBy(*x, *y);
            translation.concat();
            view.drawRect(view.bounds());
            NSGraphicsContext::restoreGraphicsState_class();
        }
        true.into()
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(WIDTH, height), false, &draw)
}

#[cfg(test)]
mod tests {
    use super::*;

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
                Content {
                    height: 8.0,
                    divider: true,
                    ..Content::default()
                }
                .draw();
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
}
