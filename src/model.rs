use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::timefmt::hhmm;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Vendor {
    Claude,
    Codex,
    Antigravity,
    OpenCode,
    Omp,
    Kimi,
    DeepSeek,
    Moonshot,
}

impl Vendor {
    pub const ALL: [Vendor; 8] = [
        Self::Claude,
        Self::Codex,
        Self::Antigravity,
        Self::OpenCode,
        Self::Omp,
        Self::Kimi,
        Self::DeepSeek,
        Self::Moonshot,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Omp => "OMP",
            Self::Kimi => "Kimi",
            Self::DeepSeek => "DeepSeek",
            Self::Moonshot => "Moonshot",
        }
    }

    /// A vendor whose quota is a prepaid balance rather than a plan. Only used
    /// to classify a row that has no reading yet.
    pub fn is_prepaid(self) -> bool {
        matches!(self, Self::DeepSeek | Self::Moonshot)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    FiveHour,
    Week,
    Other(String),
}

impl Label {
    pub fn text(&self) -> &str {
        match self {
            Self::FiveHour => "5-hour",
            Self::Week => "Week",
            Self::Other(text) => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reset {
    At(i64),
    Text(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub label: Label,
    pub left_pct: u8,
    pub resets: Reset,
    pub in_icon: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pool {
    pub name: Option<String>,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetCredit {
    pub count: u32,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Currency {
    Usd,
    Cny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreditKind {
    Prepaid,
    ApiCredits,
    UsageCredits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credits {
    pub remaining_cents: u32,
    pub limit_cents: Option<u32>,
    pub currency: Currency,
    pub available: bool,
    pub resets: Reset,
    pub kind: CreditKind,
}

impl Credits {
    pub fn prepaid_usd(cents: u32, available: bool) -> Self {
        Self {
            remaining_cents: cents,
            limit_cents: None,
            currency: Currency::Usd,
            available,
            resets: Reset::Unknown,
            kind: CreditKind::Prepaid,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quota {
    Pools {
        pools: Vec<Pool>,
        reset_credit: Option<ResetCredit>,
        extra_credits: Option<Credits>,
    },
    Credits(Credits),
    NoPlanLimits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub quota: Quota,
    pub read_at: SystemTime,
}

/// How much a vendor's tool was used on this Mac in the last 24 hours, as its
/// own command line tool counts it. A session is a Claude session, a Codex
/// thread or an Antigravity conversation that was active in that time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    pub sessions: u32,
    /// The count stopped at a page limit, so there may be more.
    pub more: bool,
    /// Claude also counts requests.
    pub requests: Option<u32>,
}

/// The sessions in the last 24 hours across vendors, for the line under the
/// gauges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Today {
    pub sessions: u32,
    pub more: bool,
    pub vendors: Vec<(Vendor, Activity)>,
}

/// Counts read within the last hour, for the vendors in the menu, in menu
/// order. `None` when no vendor has one.
pub fn today(
    rows: &[Row],
    activity: &[(Vendor, Activity, SystemTime)],
    now: SystemTime,
) -> Option<Today> {
    let vendors: Vec<(Vendor, Activity)> = rows
        .iter()
        .filter_map(|row| {
            activity
                .iter()
                .find(|(vendor, _, read_at)| *vendor == row.vendor && !is_stale(*read_at, now))
                .map(|(vendor, counts, _)| (*vendor, *counts))
        })
        .collect();
    if vendors.is_empty() {
        return None;
    }
    Some(Today {
        sessions: vendors
            .iter()
            .fold(0u32, |sum, (_, counts)| sum.saturating_add(counts.sessions)),
        more: vendors.iter().any(|(_, counts)| counts.more),
        vendors,
    })
}

/// "6 sessions, 65 requests", in the vendor's own word for a session.
pub fn activity_text(vendor: Vendor, activity: &Activity) -> String {
    let (one, many) = match vendor {
        Vendor::Codex => ("thread", "threads"),
        Vendor::Antigravity => ("conversation", "conversations"),
        _ => ("session", "sessions"),
    };
    let plus = if activity.more { "+" } else { "" };
    let word = if activity.sessions == 1 && !activity.more {
        one
    } else {
        many
    };
    let mut text = format!("{}{plus} {word}", activity.sessions);
    if let Some(requests) = activity.requests {
        let word = if requests == 1 { "request" } else { "requests" };
        text.push_str(&format!(", {requests} {word}"));
    }
    text
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
    Failed(String),
    Notice(String),
    NotFree(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub vendor: Vendor,
    pub last_good: Option<Reading>,
    pub error: Option<ProbeError>,
}

fn icon_windows(pool: &Pool) -> impl Iterator<Item = &Window> {
    pool.windows.iter().filter(|window| window.in_icon)
}

/// The user chose the 5-hour quota for the bar: a pool's 5-hour window if it
/// has one, otherwise its lowest window.
pub fn pool_value(pool: &Pool) -> Option<u8> {
    let five_hour = icon_windows(pool)
        .filter(|window| window.label == Label::FiveHour)
        .map(|window| window.left_pct)
        .max();
    five_hour.or_else(|| icon_windows(pool).map(|window| window.left_pct).min())
}

/// The highest 5-hour value among the pools. Weekly windows take no part while
/// any pool has a 5-hour window; only a vendor without one falls back to the
/// highest pool value.
pub fn vendor_value(quota: &Quota) -> Option<u8> {
    let pools = match quota {
        Quota::Pools { pools, .. } => pools,
        Quota::Credits(c) => return credits_pct(c),
        Quota::NoPlanLimits => return None,
    };
    let five_hour = pools
        .iter()
        .flat_map(icon_windows)
        .filter(|window| window.label == Label::FiveHour)
        .map(|window| window.left_pct)
        .max();
    five_hour.or_else(|| pools.iter().filter_map(pool_value).max())
}

/// The `in_icon` window that produced [`vendor_value`]. Ties go to the
/// earliest known reset; a window with a known reset beats one without.
pub fn limiting_window(quota: &Quota) -> Option<&Window> {
    let value = vendor_value(quota)?;
    let pools = match quota {
        Quota::Pools { pools, .. } => pools,
        Quota::Credits(_) | Quota::NoPlanLimits => return None,
    };
    let five_hour: Vec<&Window> = pools
        .iter()
        .flat_map(icon_windows)
        .filter(|window| window.label == Label::FiveHour && window.left_pct == value)
        .collect();
    let candidates: Vec<&Window> = if five_hour.is_empty() {
        pools
            .iter()
            .filter(|pool| pool_value(pool) == Some(value))
            .flat_map(icon_windows)
            .filter(|window| window.left_pct == value)
            .collect()
    } else {
        five_hour
    };
    earliest_reset(candidates)
}

fn earliest_reset(windows: Vec<&Window>) -> Option<&Window> {
    let mut best: Option<&Window> = None;
    for window in windows {
        let replace = match (best, &window.resets) {
            (None, _) => true,
            (Some(best), Reset::At(at)) => match &best.resets {
                Reset::At(best_at) => at < best_at,
                _ => true,
            },
            (Some(_), _) => false,
        };
        if replace {
            best = Some(window);
        }
    }
    best
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Disclosure {
    #[default]
    Collapsed,
    Single(Vendor),
    All,
}

impl Disclosure {
    pub fn toggle_vendor(self, vendor: Vendor) -> Self {
        match self {
            Self::Single(open) if open == vendor => Self::Collapsed,
            _ => Self::Single(vendor),
        }
    }

    pub fn toggle_all(self) -> Self {
        match self {
            Self::All => Self::Collapsed,
            _ => Self::All,
        }
    }
}

/// The detail rows to show, in row order. Errors and no-plan-limits rows are
/// always shown, because they have no gauge column to carry the information.
pub fn detail_vendors(rows: &[Row], disclosure: Disclosure) -> Vec<Vendor> {
    rows.iter()
        .filter(|row| {
            let always = row.error.is_some()
                || row
                    .last_good
                    .as_ref()
                    .is_some_and(|reading| reading.quota == Quota::NoPlanLimits);
            always
                || matches!(disclosure, Disclosure::All)
                || disclosure == Disclosure::Single(row.vendor)
        })
        .map(|row| row.vendor)
        .collect()
}

pub fn is_low_pct(pct: u8) -> bool {
    (1..=14).contains(&pct)
}

/// The percentage of a capped credit limit that remains, or `None` when there
/// is no limit.
pub fn credits_pct(c: &Credits) -> Option<u8> {
    let limit = c.limit_cents?;
    if c.remaining_cents == 0 {
        return Some(0);
    }
    if limit == 0 {
        return Some(100);
    }
    let pct = u64::from(c.remaining_cents) as f64 * 100.0 / f64::from(limit);
    Some(pct.round().clamp(1.0, 100.0) as u8)
}

pub fn is_low_credits(c: &Credits) -> bool {
    if !c.available {
        return true;
    }
    if c.limit_cents.is_some() && c.remaining_cents == 0 {
        return false;
    }
    if c.remaining_cents < 100 {
        return true;
    }
    matches!(credits_pct(c), Some(pct) if is_low_pct(pct))
}

pub fn is_stale(read_at: SystemTime, now: SystemTime) -> bool {
    match now.duration_since(read_at) {
        Ok(age) => age > Duration::from_secs(60 * 60),
        Err(_) => false,
    }
}

pub fn left_from_fraction(f: f64) -> Option<u8> {
    if !f.is_finite() {
        return None;
    }
    let pct = f * 100.0;
    let rounded = pct.round();
    // A quota that is not quite used up must never display as 0%.
    let value = if pct > 0.0 && rounded < 1.0 {
        1.0
    } else {
        rounded
    };
    Some(value.clamp(0.0, 100.0) as u8)
}

pub fn left_from_used(used: f64) -> Option<u8> {
    if !used.is_finite() {
        return None;
    }
    left_from_fraction((100.0 - used) / 100.0)
}

pub fn money_text(cents: u32, currency: Currency) -> String {
    let sign = match currency {
        Currency::Usd => "$",
        Currency::Cny => "¥",
    };
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

pub fn credits_note(c: &Credits) -> String {
    let lead = match c.kind {
        CreditKind::Prepaid => "Prepaid",
        CreditKind::ApiCredits => "API credits",
        CreditKind::UsageCredits => "Usage credits",
    };
    let amount = money_text(c.remaining_cents, c.currency);
    match c.limit_cents {
        Some(limit) => format!("{lead}: {amount} / {} left", money_text(limit, c.currency)),
        None => format!("{lead}: {amount} left"),
    }
}

fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(_) => 0,
    }
}

/// The plain-text reading of one row, without any stale note.
fn row_phrase(row: &Row) -> Option<String> {
    let reading = row.last_good.as_ref()?;
    let name = row.vendor.name();
    match &reading.quota {
        Quota::Pools { .. } => vendor_value(&reading.quota).map(|v| format!("{name} {v}% left")),
        Quota::Credits(c) => {
            let note = if c.available { "" } else { ", unavailable" };
            let amount = money_text(c.remaining_cents, c.currency);
            Some(match c.limit_cents {
                Some(limit) => format!(
                    "{name} {amount} of {} left{note}",
                    money_text(limit, c.currency)
                ),
                None => format!("{name} {amount} left{note}"),
            })
        }
        Quota::NoPlanLimits => Some(format!("{name} API key, no plan limits")),
    }
}

pub fn accessibility_label(rows: &[Row], now: SystemTime) -> String {
    if rows.is_empty() {
        return "Tada: No supported tools found".to_string();
    }
    let mut parts = Vec::with_capacity(rows.len());
    for row in rows {
        let name = row.vendor.name();
        let (Some(reading), Some(phrase)) = (row.last_good.as_ref(), row_phrase(row)) else {
            parts.push(if row.error.is_some() {
                format!("{name} read failed")
            } else {
                format!("{name} not read yet")
            });
            continue;
        };
        let no_limits = matches!(reading.quota, Quota::NoPlanLimits);
        let stamp = format!(", last read {}", hhmm(unix_seconds(reading.read_at)));
        let mut text = phrase;
        if row.error.is_some() {
            text.push_str(", read failed");
            if !no_limits {
                text.push_str(&stamp);
            }
        } else if !no_limits && is_stale(reading.read_at, now) {
            text.push_str(&stamp);
        }
        parts.push(text);
    }
    parts.join(", ")
}

pub fn error_line(row: &Row) -> Option<String> {
    let error = row.error.as_ref()?;
    match error {
        ProbeError::Failed(_) => match &row.last_good {
            Some(reading) => Some(format!(
                "Could not read {}. Last read {}.",
                row.vendor.name(),
                hhmm(unix_seconds(reading.read_at))
            )),
            None => Some(format!("Could not read {}.", row.vendor.name())),
        },
        ProbeError::Notice(text) | ProbeError::NotFree(text) => Some(text.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn window(label: Label, left_pct: u8, in_icon: bool) -> Window {
        Window {
            label,
            left_pct,
            resets: Reset::Unknown,
            in_icon,
        }
    }

    fn reading(quota: Quota, age: Duration) -> Reading {
        Reading {
            quota,
            read_at: SystemTime::now() - age,
        }
    }

    #[test]
    fn the_two_balance_vendors_are_prepaid() {
        let prepaid: Vec<Vendor> = Vendor::ALL
            .into_iter()
            .filter(|vendor| vendor.is_prepaid())
            .collect();
        assert_eq!(prepaid, [Vendor::DeepSeek, Vendor::Moonshot]);
    }

    #[test]
    fn pool_and_vendor_values() {
        let pool = Pool {
            name: None,
            windows: vec![
                window(Label::FiveHour, 40, true),
                window(Label::Week, 12, true),
                window(Label::Other("Extra".into()), 1, false),
            ],
        };
        // The 5-hour window wins even though the weekly value is lower.
        assert_eq!(pool_value(&pool), Some(40));

        let none = Pool {
            name: None,
            windows: vec![window(Label::Week, 50, false)],
        };
        assert_eq!(pool_value(&none), None);

        let quota = Quota::Pools {
            pools: vec![
                Pool {
                    name: Some("Gemini".into()),
                    windows: vec![window(Label::Week, 95, true)],
                },
                Pool {
                    name: Some("Claude and GPT".into()),
                    windows: vec![window(Label::Week, 0, true)],
                },
            ],
            reset_credit: None,
            extra_credits: None,
        };
        assert_eq!(vendor_value(&quota), Some(95));
        assert_eq!(
            vendor_value(&Quota::Credits(Credits::prepaid_usd(301, true))),
            None
        );
        assert_eq!(vendor_value(&Quota::NoPlanLimits), None);
    }

    fn one_pool(five_hour: Option<u8>, week: Option<u8>) -> Quota {
        let mut windows = Vec::new();
        if let Some(pct) = five_hour {
            windows.push(window(Label::FiveHour, pct, true));
        }
        if let Some(pct) = week {
            windows.push(window(Label::Week, pct, true));
        }
        Quota::Pools {
            pools: vec![Pool {
                name: None,
                windows,
            }],
            reset_credit: None,
            extra_credits: None,
        }
    }

    #[test]
    fn the_five_hour_window_is_the_shown_value() {
        assert_eq!(vendor_value(&one_pool(Some(97), Some(92))), Some(97));
        assert_eq!(vendor_value(&one_pool(Some(97), Some(3))), Some(97));
        assert_eq!(vendor_value(&one_pool(Some(0), Some(90))), Some(0));
    }

    #[test]
    fn a_weekly_only_pool_does_not_beat_a_five_hour_window() {
        let quota = |weekly: u8| Quota::Pools {
            pools: vec![
                Pool {
                    name: Some("Gemini".into()),
                    windows: vec![
                        window(Label::FiveHour, 64, true),
                        window(Label::Week, 87, true),
                    ],
                },
                Pool {
                    name: Some("Claude and GPT".into()),
                    windows: vec![window(Label::Week, weekly, true)],
                },
            ],
            reset_credit: None,
            extra_credits: None,
        };
        assert_eq!(vendor_value(&quota(95)), Some(64));
        assert_eq!(vendor_value(&quota(0)), Some(64));
    }

    #[test]
    fn a_vendor_without_a_five_hour_window_reads_its_lowest_window() {
        let quota = Quota::Pools {
            pools: vec![
                Pool {
                    name: None,
                    windows: vec![window(Label::Week, 40, true)],
                },
                Pool {
                    name: None,
                    windows: vec![window(Label::Week, 12, true)],
                },
            ],
            reset_credit: None,
            extra_credits: None,
        };
        assert_eq!(
            pool_value(&Pool {
                name: None,
                windows: vec![window(Label::Week, 40, true)],
            }),
            Some(40)
        );
        assert_eq!(vendor_value(&quota), Some(40));
    }

    #[test]
    fn five_hour_windows_outside_the_bar_are_ignored() {
        let pool = Pool {
            name: None,
            windows: vec![
                window(Label::FiveHour, 90, false),
                window(Label::Week, 20, true),
            ],
        };
        assert_eq!(pool_value(&pool), Some(20));
        assert_eq!(
            vendor_value(&Quota::Pools {
                pools: vec![pool],
                reset_credit: None,
                extra_credits: None,
            }),
            Some(20)
        );
    }

    #[test]
    fn the_accessibility_label_shows_the_five_hour_window() {
        let now = SystemTime::now();
        let rows = vec![Row {
            vendor: Vendor::Claude,
            last_good: Some(reading(
                one_pool(Some(97), Some(92)),
                Duration::from_secs(60),
            )),
            error: None,
        }];
        assert_eq!(accessibility_label(&rows, now), "Claude 97% left");
    }

    #[test]
    fn low_thresholds() {
        assert!(!is_low_pct(0));
        assert!(is_low_pct(1));
        assert!(is_low_pct(14));
        assert!(!is_low_pct(15));
        assert!(!is_low_credits(&Credits::prepaid_usd(100, true)));
        assert!(is_low_credits(&Credits::prepaid_usd(99, true)));
        assert!(is_low_credits(&Credits::prepaid_usd(1000, false)));
        assert!(is_low_credits(&Credits::prepaid_usd(0, true)));
    }

    fn capped(cents: u32, limit: u32, available: bool) -> Credits {
        Credits {
            remaining_cents: cents,
            limit_cents: Some(limit),
            currency: Currency::Usd,
            available,
            resets: Reset::Unknown,
            kind: CreditKind::UsageCredits,
        }
    }

    #[test]
    fn credit_percentages() {
        assert_eq!(credits_pct(&Credits::prepaid_usd(301, true)), None);
        assert_eq!(credits_pct(&capped(0, 5000, true)), Some(0));
        assert_eq!(credits_pct(&capped(3150, 5000, true)), Some(63));
        assert_eq!(credits_pct(&capped(125, 1000, true)), Some(13));
        assert_eq!(credits_pct(&capped(1, 1000, true)), Some(1));
        assert_eq!(credits_pct(&capped(1, u32::MAX, true)), Some(1));
        assert_eq!(credits_pct(&capped(u32::MAX, 1, true)), Some(100));
        assert_eq!(credits_pct(&capped(1, 0, true)), Some(100));
        assert_eq!(credits_pct(&capped(u32::MAX, u32::MAX, true)), Some(100));
    }

    #[test]
    fn credit_low_rules() {
        assert!(!is_low_credits(&capped(0, 5000, true)));
        assert!(is_low_credits(&capped(0, 5000, false)));
        assert!(is_low_credits(&capped(99, 5000, true)));
        assert!(is_low_credits(&capped(700, 5000, true)));
        assert!(!is_low_credits(&capped(750, 5000, true)));
        assert!(!is_low_credits(&capped(5000, 5000, true)));
    }

    #[test]
    fn staleness_is_strictly_over_an_hour() {
        let now = SystemTime::now();
        assert!(!is_stale(now - Duration::from_secs(3600), now));
        assert!(is_stale(now - Duration::from_secs(3601), now));
        assert!(!is_stale(now + Duration::from_secs(60), now));
    }

    #[test]
    fn rounding_rules() {
        assert_eq!(left_from_fraction(0.0), Some(0));
        assert_eq!(left_from_fraction(0.001), Some(1));
        assert_eq!(left_from_fraction(0.004), Some(1));
        assert_eq!(left_from_fraction(0.0049), Some(1));
        assert_eq!(left_from_fraction(0.905), Some(91));
        assert_eq!(left_from_fraction(1.0), Some(100));
        assert_eq!(left_from_fraction(1.7), Some(100));
        assert_eq!(left_from_fraction(-0.5), Some(0));
        assert_eq!(left_from_fraction(f64::NAN), None);
        assert_eq!(left_from_fraction(f64::INFINITY), None);

        assert_eq!(left_from_used(0.0), Some(100));
        assert_eq!(left_from_used(16.0), Some(84));
        assert_eq!(left_from_used(99.9), Some(1));
        assert_eq!(left_from_used(100.0), Some(0));
        assert_eq!(left_from_used(120.0), Some(0));
        assert_eq!(left_from_used(f64::NAN), None);
    }

    #[test]
    fn money_is_formatted_in_cents() {
        assert_eq!(money_text(301, Currency::Usd), "$3.01");
        assert_eq!(money_text(0, Currency::Usd), "$0.00");
        assert_eq!(money_text(42, Currency::Usd), "$0.42");
        assert_eq!(money_text(123456, Currency::Usd), "$1234.56");
        assert_eq!(money_text(301, Currency::Cny), "¥3.01");
    }

    #[test]
    fn credit_notes_read_the_kind_and_limit() {
        assert_eq!(
            credits_note(&capped(1420, 5000, true)),
            "Usage credits: $14.20 / $50.00 left"
        );
        assert_eq!(
            credits_note(&Credits::prepaid_usd(1420, true)),
            "Prepaid: $14.20 left"
        );
        let api = Credits {
            kind: CreditKind::ApiCredits,
            ..capped(1420, 5000, true)
        };
        assert_eq!(credits_note(&api), "API credits: $14.20 / $50.00 left");
    }

    #[test]
    fn accessibility_label_reads_values() {
        let now = SystemTime::now();
        let claude = Quota::Pools {
            pools: vec![Pool {
                name: None,
                windows: vec![
                    window(Label::FiveHour, 94, true),
                    window(Label::Week, 97, true),
                ],
            }],
            reset_credit: None,
            extra_credits: None,
        };
        let rows = vec![
            Row {
                vendor: Vendor::Claude,
                last_good: Some(reading(claude, Duration::from_secs(60))),
                error: None,
            },
            Row {
                vendor: Vendor::Codex,
                last_good: Some(reading(Quota::NoPlanLimits, Duration::from_secs(60))),
                error: None,
            },
            Row {
                vendor: Vendor::Antigravity,
                last_good: None,
                error: None,
            },
            Row {
                vendor: Vendor::DeepSeek,
                last_good: Some(reading(
                    Quota::Credits(Credits::prepaid_usd(301, true)),
                    Duration::from_secs(60),
                )),
                error: None,
            },
        ];
        assert_eq!(
            accessibility_label(&rows, now),
            "Claude 94% left, Codex API key, no plan limits, Antigravity not read yet, DeepSeek $3.01 left"
        );
    }

    #[test]
    fn accessibility_label_handles_stale_and_empty() {
        let now = SystemTime::now();
        let rows = vec![Row {
            vendor: Vendor::Claude,
            last_good: Some(reading(
                Quota::Pools {
                    pools: vec![Pool {
                        name: None,
                        windows: vec![window(Label::FiveHour, 97, true)],
                    }],
                    reset_credit: None,
                    extra_credits: None,
                },
                Duration::from_secs(2 * 60 * 60),
            )),
            error: None,
        }];
        let label = accessibility_label(&rows, now);
        assert!(label.starts_with("Claude 97% left, last read "), "{label}");
        assert_eq!(label.len(), "Claude 97% left, last read 00:00".len());
        assert_eq!(
            accessibility_label(&[], now),
            "Tada: No supported tools found"
        );
    }

    #[test]
    fn a_failed_read_says_so_without_the_error_text() {
        let now = SystemTime::now();
        let rows = vec![
            Row {
                vendor: Vendor::Claude,
                last_good: Some(reading(
                    one_pool(Some(97), Some(92)),
                    Duration::from_secs(60),
                )),
                error: Some(ProbeError::Failed("exit 1: secret".into())),
            },
            Row {
                vendor: Vendor::Codex,
                last_good: None,
                error: Some(ProbeError::Failed("no reply".into())),
            },
        ];
        let label = accessibility_label(&rows, now);
        assert!(
            label.starts_with("Claude 97% left, read failed, last read "),
            "{label}"
        );
        assert!(label.ends_with(", Codex read failed"), "{label}");
        assert_eq!(
            label.len(),
            "Claude 97% left, read failed, last read 00:00, Codex read failed".len()
        );
        assert!(!label.contains("secret"), "{label}");
    }

    #[test]
    fn a_failed_read_of_an_api_key_has_no_read_time() {
        let now = SystemTime::now();
        let rows = vec![Row {
            vendor: Vendor::Codex,
            last_good: Some(reading(Quota::NoPlanLimits, Duration::from_secs(60))),
            error: Some(ProbeError::Notice("no reply".into())),
        }];
        assert_eq!(
            accessibility_label(&rows, now),
            "Codex API key, no plan limits, read failed"
        );
    }

    #[test]
    fn an_unavailable_balance_says_unavailable() {
        let now = SystemTime::now();
        let rows = vec![Row {
            vendor: Vendor::DeepSeek,
            last_good: Some(reading(
                Quota::Credits(Credits::prepaid_usd(301, false)),
                Duration::from_secs(60),
            )),
            error: None,
        }];
        assert_eq!(
            accessibility_label(&rows, now),
            "DeepSeek $3.01 left, unavailable"
        );
    }

    #[test]
    fn a_capped_credit_says_how_much_of_the_limit_is_left() {
        let now = SystemTime::now();
        let rows = vec![
            Row {
                vendor: Vendor::OpenCode,
                last_good: Some(reading(
                    Quota::Credits(capped(3150, 5000, true)),
                    Duration::from_secs(60),
                )),
                error: None,
            },
            Row {
                vendor: Vendor::Moonshot,
                last_good: Some(reading(
                    Quota::Credits(Credits::prepaid_usd(301, false)),
                    Duration::from_secs(60),
                )),
                error: None,
            },
        ];
        assert_eq!(
            accessibility_label(&rows, now),
            "OpenCode $31.50 of $50.00 left, Moonshot $3.01 left, unavailable"
        );
    }

    #[test]
    fn error_lines() {
        let now = SystemTime::now();
        let mut row = Row {
            vendor: Vendor::Claude,
            last_good: Some(Reading {
                quota: Quota::NoPlanLimits,
                read_at: now,
            }),
            error: Some(ProbeError::Failed("exit 1".into())),
        };
        let line = error_line(&row).unwrap();
        assert!(line.starts_with("Could not read Claude. Last read "));
        row.last_good = None;
        assert_eq!(error_line(&row).unwrap(), "Could not read Claude.");
        row.error = Some(ProbeError::Notice(
            "Key is stored by a command, not supported".into(),
        ));
        assert_eq!(
            error_line(&row).unwrap(),
            "Key is stored by a command, not supported"
        );
        row.error = None;
        assert_eq!(error_line(&row), None);
    }

    fn resets(label: Label, left_pct: u8, resets: Reset) -> Window {
        Window {
            label,
            left_pct,
            resets,
            in_icon: true,
        }
    }

    fn quota(pools: Vec<Pool>) -> Quota {
        Quota::Pools {
            pools,
            reset_credit: None,
            extra_credits: None,
        }
    }

    #[test]
    fn the_limiting_window_is_the_five_hour_window() {
        let five_hour = resets(Label::FiveHour, 60, Reset::At(300));
        let weekly = resets(Label::Week, 90, Reset::At(100));
        let q = quota(vec![
            Pool {
                name: None,
                windows: vec![five_hour.clone(), weekly],
            },
            Pool {
                name: None,
                windows: vec![resets(Label::Week, 20, Reset::At(50))],
            },
        ]);
        assert_eq!(limiting_window(&q), Some(&five_hour));
    }

    #[test]
    fn a_tie_in_the_five_hour_window_takes_the_earliest_reset() {
        let late = resets(Label::FiveHour, 50, Reset::At(300));
        let early = resets(Label::FiveHour, 50, Reset::At(200));
        let q = quota(vec![
            Pool {
                name: Some("Gemini".into()),
                windows: vec![late, resets(Label::Week, 10, Reset::At(10))],
            },
            Pool {
                name: Some("Claude and GPT".into()),
                windows: vec![early.clone(), resets(Label::Week, 5, Reset::At(1))],
            },
        ]);
        assert_eq!(vendor_value(&q), Some(50));
        assert_eq!(limiting_window(&q), Some(&early));
    }

    #[test]
    fn a_known_reset_beats_an_unknown_one_and_missing_resets_keep_the_first() {
        let unknown = resets(Label::FiveHour, 80, Reset::Unknown);
        let known = resets(Label::FiveHour, 80, Reset::At(1_000));
        let q = quota(vec![Pool {
            name: None,
            windows: vec![unknown, known.clone()],
        }]);
        assert_eq!(limiting_window(&q), Some(&known));

        let first = resets(Label::FiveHour, 80, Reset::Text("soon".into()));
        let second = resets(Label::FiveHour, 80, Reset::Unknown);
        let q = quota(vec![Pool {
            name: None,
            windows: vec![first.clone(), second],
        }]);
        assert_eq!(limiting_window(&q), Some(&first));
    }

    #[test]
    fn a_vendor_without_a_five_hour_window_uses_the_best_pools_windows() {
        let best = resets(Label::Week, 40, Reset::At(300));
        let q = quota(vec![
            Pool {
                name: None,
                windows: vec![resets(Label::Week, 12, Reset::At(10))],
            },
            Pool {
                name: None,
                windows: vec![resets(Label::Week, 40, Reset::At(500)), best.clone()],
            },
        ]);
        assert_eq!(vendor_value(&q), Some(40));
        assert_eq!(limiting_window(&q), Some(&best));
    }

    #[test]
    fn windows_outside_the_bar_are_never_the_limiting_window() {
        let shown = resets(Label::Week, 60, Reset::At(90));
        let q = quota(vec![Pool {
            name: None,
            windows: vec![
                Window {
                    in_icon: false,
                    ..resets(Label::FiveHour, 100, Reset::At(1))
                },
                Window {
                    in_icon: false,
                    ..resets(Label::Week, 5, Reset::At(2))
                },
                shown.clone(),
            ],
        }]);
        assert_eq!(vendor_value(&q), Some(60));
        assert_eq!(limiting_window(&q), Some(&shown));
    }

    #[test]
    fn balance_and_no_plan_limits_have_no_limiting_window() {
        assert_eq!(
            limiting_window(&Quota::Credits(Credits::prepaid_usd(301, true))),
            None
        );
        assert_eq!(limiting_window(&Quota::NoPlanLimits), None);
        assert_eq!(limiting_window(&quota(Vec::new())), None);
    }

    #[test]
    fn disclosure_toggles() {
        let collapsed = Disclosure::default();
        assert_eq!(collapsed, Disclosure::Collapsed);
        assert_eq!(
            collapsed.toggle_vendor(Vendor::Claude),
            Disclosure::Single(Vendor::Claude)
        );
        assert_eq!(collapsed.toggle_all(), Disclosure::All);

        let single = Disclosure::Single(Vendor::Claude);
        assert_eq!(single.toggle_vendor(Vendor::Claude), Disclosure::Collapsed);
        assert_eq!(
            single.toggle_vendor(Vendor::Codex),
            Disclosure::Single(Vendor::Codex)
        );
        assert_eq!(single.toggle_all(), Disclosure::All);

        assert_eq!(
            Disclosure::All.toggle_vendor(Vendor::DeepSeek),
            Disclosure::Single(Vendor::DeepSeek)
        );
        assert_eq!(Disclosure::All.toggle_all(), Disclosure::Collapsed);
    }

    fn detail_rows() -> Vec<Row> {
        vec![
            Row {
                vendor: Vendor::Claude,
                last_good: Some(reading(
                    quota(vec![Pool {
                        name: None,
                        windows: vec![resets(Label::FiveHour, 90, Reset::Unknown)],
                    }]),
                    Duration::from_secs(0),
                )),
                error: None,
            },
            Row {
                vendor: Vendor::Codex,
                last_good: None,
                error: Some(ProbeError::Failed("exit 1".into())),
            },
            Row {
                vendor: Vendor::Antigravity,
                last_good: Some(reading(Quota::NoPlanLimits, Duration::from_secs(0))),
                error: None,
            },
            Row {
                vendor: Vendor::DeepSeek,
                last_good: None,
                error: None,
            },
        ]
    }

    #[test]
    fn collapsed_details_keep_errors_and_rows_without_a_gauge() {
        assert_eq!(
            detail_vendors(&detail_rows(), Disclosure::Collapsed),
            [Vendor::Codex, Vendor::Antigravity]
        );
    }

    #[test]
    fn single_details_add_the_chosen_vendor_in_row_order() {
        let rows = detail_rows();
        assert_eq!(
            detail_vendors(&rows, Disclosure::Single(Vendor::Claude)),
            [Vendor::Claude, Vendor::Codex, Vendor::Antigravity]
        );
        assert_eq!(
            detail_vendors(&rows, Disclosure::Single(Vendor::DeepSeek)),
            [Vendor::Codex, Vendor::Antigravity, Vendor::DeepSeek]
        );
        assert_eq!(
            detail_vendors(&detail_rows()[..2], Disclosure::Single(Vendor::DeepSeek)),
            [Vendor::Codex]
        );
    }

    #[test]
    fn all_details_list_every_row_in_order() {
        assert_eq!(
            detail_vendors(&detail_rows(), Disclosure::All),
            [
                Vendor::Claude,
                Vendor::Codex,
                Vendor::Antigravity,
                Vendor::DeepSeek
            ]
        );
        assert!(detail_vendors(&[], Disclosure::All).is_empty());
    }
}
