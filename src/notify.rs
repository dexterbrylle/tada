//! Quota threshold alerts and the floating macOS notification banner.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAttributedStringNSExtendedStringDrawing, NSBackingStoreType, NSBezierPath, NSColor, NSEvent,
    NSFont, NSFontAttributeName, NSFontWeightRegular, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSLineBreakMode, NSMutableParagraphStyle, NSPanel,
    NSParagraphStyle, NSParagraphStyleAttributeName, NSScreen, NSStatusWindowLevel,
    NSStringDrawingOptions, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSPoint, NSRect, NSSize, NSString, NSTimer,
};

use crate::model::{Label, Pool, ProbeError, Quota, Reading, Reset, Vendor, Window};
use crate::palette::{self, Rgb};
use crate::timefmt::reset_text;

pub const BANNER_DURATION_SECS: f64 = 5.0;

const BANNER_WIDTH: f64 = 312.0;
const BANNER_HEIGHT: f64 = 72.0;
const BANNER_INSET: f64 = 16.0;
const CARD_RADIUS: f64 = 14.0;
const ACCENT_X: f64 = 16.0;
const ACCENT_Y: f64 = 14.0;
const ACCENT_WIDTH: f64 = 4.0;
const TEXT_X: f64 = 30.0;
const TEXT_RIGHT_INSET: f64 = 16.0;
const TITLE_TOP: f64 = 15.0;
const TITLE_HEIGHT: f64 = 18.0;
const BODY_TOP: f64 = 36.0;
const BODY_HEIGHT: f64 = 17.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowKind {
    FiveHour,
    Week,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AlertTier {
    Approaching,
    Low,
    Critical,
}

impl WindowKind {
    fn quota_word(self) -> &'static str {
        match self {
            Self::FiveHour => "5-hour",
            Self::Week => "Weekly",
        }
    }
}

impl AlertTier {
    fn rank(self) -> u8 {
        match self {
            Self::Approaching => 1,
            Self::Low => 2,
            Self::Critical => 3,
        }
    }
}

fn tier_rank(tier: Option<AlertTier>) -> u8 {
    tier.map_or(0, AlertTier::rank)
}

fn alert_tier(kind: WindowKind, left_pct: u8) -> Option<AlertTier> {
    match kind {
        WindowKind::FiveHour => match left_pct {
            0 => Some(AlertTier::Critical),
            1..=5 => Some(AlertTier::Low),
            6..=25 => Some(AlertTier::Approaching),
            _ => None,
        },
        WindowKind::Week => match left_pct {
            0..=1 => Some(AlertTier::Critical),
            2..=25 => Some(AlertTier::Low),
            26..=50 => Some(AlertTier::Approaching),
            _ => None,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaAlert {
    pub vendor: Vendor,
    pub pool: Option<String>,
    pub window: WindowKind,
    pub tier: AlertTier,
    pub left_pct: u8,
    pub title: String,
    pub body: String,
    pub critical: bool,
}

impl QuotaAlert {
    fn new(
        vendor: Vendor,
        pool: Option<&str>,
        window: WindowKind,
        tier: AlertTier,
        quota: &Window,
        now: i64,
    ) -> Self {
        let pool = pool.filter(|name| !name.is_empty());
        let title = match pool {
            Some(name) => format!("{} ({name}) · {} quota", vendor.name(), window.quota_word()),
            None => format!("{} · {} quota", vendor.name(), window.quota_word()),
        };
        let base = if quota.left_pct == 0 {
            "Used up".to_string()
        } else {
            format!("{}% left", quota.left_pct)
        };
        let resets = reset_text(&quota.resets, now);
        let body = if resets.is_empty() {
            base
        } else {
            format!("{base} · Resets {resets}")
        };
        let critical = match window {
            WindowKind::FiveHour => quota.left_pct <= 5,
            WindowKind::Week => quota.left_pct <= 1,
        };
        Self {
            vendor,
            pool: pool.map(str::to_string),
            window,
            tier,
            left_pct: quota.left_pct,
            title,
            body,
            critical,
        }
    }
}

#[derive(Clone, Debug)]
struct WindowState {
    tier: Option<AlertTier>,
    resets_at: Option<i64>,
}

impl WindowState {
    fn observe_reset_at(&mut self, resets_at: Option<i64>) {
        if let Some(at) = resets_at {
            if self.resets_at.is_none_or(|old| at > old) {
                self.resets_at = Some(at);
            }
        }
    }
}

#[derive(Default)]
pub struct QuotaNotifier {
    windows: HashMap<(Vendor, Option<String>, usize, WindowKind), WindowState>,
}

impl QuotaNotifier {
    pub fn observe(&mut self, vendor: Vendor, reading: &Reading, now: i64) -> Vec<QuotaAlert> {
        let Quota::Pools { pools, .. } = &reading.quota else {
            return Vec::new();
        };
        let mut alerts = Vec::new();
        let mut occurrences: HashMap<(Option<String>, WindowKind), usize> = HashMap::new();
        for pool in pools {
            self.observe_pool(vendor, pool, now, &mut occurrences, &mut alerts);
        }
        alerts
    }

    pub fn observe_result(
        &mut self,
        vendor: Vendor,
        result: Result<&Reading, &ProbeError>,
        now: i64,
    ) -> Vec<QuotaAlert> {
        match result {
            Ok(reading) => self.observe(vendor, reading, now),
            Err(_) => Vec::new(),
        }
    }

    fn observe_pool(
        &mut self,
        vendor: Vendor,
        pool: &Pool,
        now: i64,
        occurrences: &mut HashMap<(Option<String>, WindowKind), usize>,
        alerts: &mut Vec<QuotaAlert>,
    ) {
        for window in &pool.windows {
            let kind = match window.label {
                Label::FiveHour => WindowKind::FiveHour,
                Label::Week => WindowKind::Week,
                Label::Other(_) => continue,
            };
            let occurrence = occurrences.entry((pool.name.clone(), kind)).or_insert(0);
            let index = *occurrence;
            *occurrence += 1;
            let key = (vendor, pool.name.clone(), index, kind);
            let current = alert_tier(kind, window.left_pct);
            let resets_at = match window.resets {
                Reset::At(at) => Some(at),
                Reset::Text(_) | Reset::Unknown => None,
            };
            let Some(state) = self.windows.get_mut(&key) else {
                self.windows.insert(
                    key,
                    WindowState {
                        tier: current,
                        resets_at,
                    },
                );
                continue;
            };
            let current_rank = tier_rank(current);
            let elapsed_reset = matches!(
                (resets_at, state.resets_at),
                (Some(new), Some(old)) if now >= old && new > old
            );
            if elapsed_reset {
                let new_reset = resets_at;
                state.resets_at = new_reset;
                if let Some(tier) = current {
                    alerts.push(QuotaAlert::new(
                        vendor,
                        pool.name.as_deref(),
                        kind,
                        tier,
                        window,
                        now,
                    ));
                    state.tier = Some(tier);
                } else {
                    state.tier = None;
                }
                continue;
            }
            let previous_rank = tier_rank(state.tier);
            let newer_reset = matches!(
                (resets_at, state.resets_at),
                (Some(new), Some(old)) if new > old
            );
            if current_rank < previous_rank || (newer_reset && current_rank <= previous_rank) {
                state.tier = current;
                state.observe_reset_at(resets_at);
                continue;
            }
            if current_rank > previous_rank {
                if let Some(tier) = current {
                    alerts.push(QuotaAlert::new(
                        vendor,
                        pool.name.as_deref(),
                        kind,
                        tier,
                        window,
                        now,
                    ));
                    state.tier = Some(tier);
                    state.resets_at = None;
                    state.observe_reset_at(resets_at);
                }
            } else {
                state.observe_reset_at(resets_at);
            }
        }
    }
}

#[derive(Default, Debug)]
pub struct BannerQueue {
    active: Option<QuotaAlert>,
    pending: VecDeque<QuotaAlert>,
}

impl BannerQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, alert: QuotaAlert) {
        if self.active.is_none() {
            self.active = Some(alert);
            return;
        }
        if self.active.as_ref() == Some(&alert) || self.pending.contains(&alert) {
            return;
        }
        self.pending.push_back(alert);
    }

    pub fn current(&self) -> Option<&QuotaAlert> {
        self.active.as_ref()
    }

    pub fn pending(&self) -> &VecDeque<QuotaAlert> {
        &self.pending
    }

    pub fn dismiss(&mut self) -> Option<QuotaAlert> {
        self.active = self.pending.pop_front();
        self.active.clone()
    }

    pub fn clear(&mut self) {
        self.active = None;
        self.pending.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.pending.is_empty()
    }
}

struct BannerViewState {
    alert: RefCell<Option<QuotaAlert>>,
    shared: Weak<BannerShared>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = BannerViewState]
    struct BannerView;

    impl BannerView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            autoreleasepool(|_| {
                let alert = self.ivars().alert.borrow().clone();
                let bounds = self.bounds();
                let dark = dark_appearance();
                draw_card(bounds, dark);
                let Some(alert) = alert else {
                    return;
                };
                let accent_color = if alert.critical {
                    NSColor::systemRedColor()
                } else {
                    let Rgb(r, g, b) = palette::accent(alert.vendor, dark);
                    srgb(Rgb(r, g, b), 1.0)
                };
                let bar = NSRect::new(
                    NSPoint::new(ACCENT_X, ACCENT_Y),
                    NSSize::new(ACCENT_WIDTH, bounds.size.height - 2.0 * ACCENT_Y),
                );
                accent_color.setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    bar,
                    ACCENT_WIDTH / 2.0,
                    ACCENT_WIDTH / 2.0,
                )
                .fill();
                let title_font =
                    NSFont::systemFontOfSize_weight(13.0, unsafe { NSFontWeightSemibold });
                let body_font =
                    NSFont::systemFontOfSize_weight(12.0, unsafe { NSFontWeightRegular });
                draw_text(
                    &alert.title,
                    TITLE_TOP,
                    TITLE_HEIGHT,
                    &title_font,
                    &NSColor::labelColor(),
                );
                draw_text(
                    &alert.body,
                    BODY_TOP,
                    BODY_HEIGHT,
                    &body_font,
                    &NSColor::secondaryLabelColor(),
                );
            });
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _: &NSEvent) {
            if let Some(shared) = self.ivars().shared.upgrade() {
                advance(&shared);
            }
        }
    }
);

impl BannerView {
    fn new(mtm: MainThreadMarker, shared: Weak<BannerShared>) -> Retained<Self> {
        let state = BannerViewState {
            alert: RefCell::new(None),
            shared,
        };
        unsafe {
            msg_send![
                super(Self::alloc(mtm).set_ivars(state)),
                initWithFrame: rect(0.0, 0.0, BANNER_WIDTH, BANNER_HEIGHT)
            ]
        }
    }

    fn set_alert(&self, alert: Option<QuotaAlert>) {
        *self.ivars().alert.borrow_mut() = alert;
        self.setNeedsDisplay(true);
    }
}

struct BannerShared {
    mtm: MainThreadMarker,
    panel: Retained<NSPanel>,
    view: Retained<BannerView>,
    queue: RefCell<BannerQueue>,
    timer: RefCell<Option<Retained<NSTimer>>>,
}

pub struct BannerHost {
    shared: Rc<BannerShared>,
}

impl BannerHost {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let shared = Rc::new_cyclic(|weak| {
            let view = BannerView::new(mtm, weak.clone());
            let panel = make_panel(mtm, &view);
            BannerShared {
                mtm,
                panel,
                view,
                queue: RefCell::new(BannerQueue::new()),
                timer: RefCell::new(None),
            }
        });
        Self { shared }
    }

    pub fn enqueue(&mut self, alert: QuotaAlert) {
        let started = {
            let mut queue = self.shared.queue.borrow_mut();
            let idle = queue.current().is_none();
            queue.enqueue(alert);
            if idle {
                queue.current().cloned()
            } else {
                None
            }
        };
        if let Some(alert) = started {
            show_alert(&self.shared, alert);
        }
    }

    pub fn dismiss_all(&mut self) {
        invalidate_timer(&self.shared);
        self.shared.queue.borrow_mut().clear();
        hide(&self.shared);
        self.shared.panel.close();
    }
}

fn make_panel(mtm: MainThreadMarker, view: &BannerView) -> Retained<NSPanel> {
    unsafe {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect(0.0, 0.0, BANNER_WIDTH, BANNER_HEIGHT),
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setIgnoresMouseEvents(false);
        panel.setReleasedWhenClosed(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        let content: &NSView = view;
        panel.setContentView(Some(content));
        panel
    }
}

fn invalidate_timer(shared: &BannerShared) {
    if let Some(timer) = shared.timer.borrow_mut().take() {
        timer.invalidate();
    }
}

fn show_alert(shared: &Rc<BannerShared>, alert: QuotaAlert) {
    invalidate_timer(shared);
    shared.view.set_alert(Some(alert));
    position_panel(shared);
    shared.panel.orderFrontRegardless();
    let weak = Rc::downgrade(shared);
    let timer = crate::app::common_timer(BANNER_DURATION_SECS, false, move |_| {
        if let Some(shared) = weak.upgrade() {
            advance(&shared);
        }
    });
    *shared.timer.borrow_mut() = Some(timer);
}

fn advance(shared: &Rc<BannerShared>) {
    invalidate_timer(shared);
    let next = shared.queue.borrow_mut().dismiss();
    match next {
        Some(alert) => show_alert(shared, alert),
        None => hide(shared),
    }
}

fn hide(shared: &BannerShared) {
    shared.view.set_alert(None);
    shared.panel.orderOut(None);
}

fn position_panel(shared: &BannerShared) {
    let visible = NSScreen::mainScreen(shared.mtm).map(|screen| screen.visibleFrame());
    let origin = match visible {
        Some(frame) => NSPoint::new(
            frame.origin.x + frame.size.width - BANNER_WIDTH - BANNER_INSET,
            frame.origin.y + frame.size.height - BANNER_HEIGHT - BANNER_INSET,
        ),
        None => NSPoint::new(BANNER_INSET, BANNER_INSET),
    };
    let frame = NSRect::new(origin, NSSize::new(BANNER_WIDTH, BANNER_HEIGHT));
    shared.panel.setFrame_display(frame, true);
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn from_top(mut frame: NSRect, height: f64) -> NSRect {
    frame.origin.y = height - frame.origin.y - frame.size.height;
    frame
}

fn srgb(Rgb(r, g, b): Rgb, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        alpha,
    )
}

fn dark_appearance() -> bool {
    let names =
        objc2_foundation::NSArray::from_slice(&[unsafe { NSAppearanceNameDarkAqua }, unsafe {
            NSAppearanceNameAqua
        }]);
    NSAppearance::currentDrawingAppearance()
        .bestMatchFromAppearancesWithNames(&names)
        .is_some_and(|name| &*name == unsafe { NSAppearanceNameDarkAqua })
}

fn draw_card(bounds: NSRect, dark: bool) {
    let card =
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, CARD_RADIUS, CARD_RADIUS);
    let fill = if dark {
        srgb(Rgb(0x1C, 0x1D, 0x22), 0.90)
    } else {
        srgb(Rgb(0xFF, 0xFF, 0xFF), 0.94)
    };
    fill.setFill();
    card.fill();
    let rim = NSRect::new(
        NSPoint::new(0.5, 0.5),
        NSSize::new(bounds.size.width - 1.0, bounds.size.height - 1.0),
    );
    let rim_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        rim,
        CARD_RADIUS - 0.5,
        CARD_RADIUS - 0.5,
    );
    rim_path.setLineWidth(1.0);
    let rim_color = if dark {
        NSColor::whiteColor().colorWithAlphaComponent(0.14)
    } else {
        NSColor::blackColor().colorWithAlphaComponent(0.08)
    };
    rim_color.setStroke();
    rim_path.stroke();
}

fn draw_text(value: &str, top: f64, height: f64, font: &NSFont, color: &NSColor) {
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    let keys = [
        unsafe { NSFontAttributeName },
        unsafe { NSForegroundColorAttributeName },
        unsafe { NSParagraphStyleAttributeName },
    ];
    let paragraph_ref: &NSParagraphStyle = &paragraph;
    let objects: [&AnyObject; 3] = [font, color, paragraph_ref];
    let attributes = NSDictionary::from_slices(&keys, &objects);
    let string = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(value),
            Some(&attributes),
        )
    };
    let frame = rect(
        TEXT_X,
        top,
        BANNER_WIDTH - TEXT_X - TEXT_RIGHT_INSET,
        height,
    );
    string.drawWithRect_options_context(
        from_top(frame, BANNER_HEIGHT),
        NSStringDrawingOptions::UsesLineFragmentOrigin
            | NSStringDrawingOptions::TruncatesLastVisibleLine,
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_duration_is_five_seconds() {
        assert_eq!(BANNER_DURATION_SECS, 5.0);
    }

    #[test]
    fn threshold_tiers_follow_the_label() {
        assert_eq!(alert_tier(WindowKind::FiveHour, 26), None);
        assert_eq!(
            alert_tier(WindowKind::FiveHour, 25),
            Some(AlertTier::Approaching)
        );
        assert_eq!(
            alert_tier(WindowKind::FiveHour, 6),
            Some(AlertTier::Approaching)
        );
        assert_eq!(alert_tier(WindowKind::FiveHour, 5), Some(AlertTier::Low));
        assert_eq!(alert_tier(WindowKind::FiveHour, 1), Some(AlertTier::Low));
        assert_eq!(
            alert_tier(WindowKind::FiveHour, 0),
            Some(AlertTier::Critical)
        );

        assert_eq!(alert_tier(WindowKind::Week, 51), None);
        assert_eq!(
            alert_tier(WindowKind::Week, 50),
            Some(AlertTier::Approaching)
        );
        assert_eq!(
            alert_tier(WindowKind::Week, 26),
            Some(AlertTier::Approaching)
        );
        assert_eq!(alert_tier(WindowKind::Week, 25), Some(AlertTier::Low));
        assert_eq!(alert_tier(WindowKind::Week, 2), Some(AlertTier::Low));
        assert_eq!(alert_tier(WindowKind::Week, 1), Some(AlertTier::Critical));
        assert_eq!(alert_tier(WindowKind::Week, 0), Some(AlertTier::Critical));
    }
}
