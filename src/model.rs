use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::timefmt::hhmm;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Vendor {
    Claude,
    Codex,
    Antigravity,
    DeepSeek,
}

impl Vendor {
    pub const ALL: [Vendor; 4] = [Self::Claude, Self::Codex, Self::Antigravity, Self::DeepSeek];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::DeepSeek => "DeepSeek",
        }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quota {
    Pools {
        pools: Vec<Pool>,
        reset_credit: Option<ResetCredit>,
    },
    Balance {
        cents: u32,
        available: bool,
    },
    NoPlanLimits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub quota: Quota,
    pub read_at: SystemTime,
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
        Quota::Balance { .. } | Quota::NoPlanLimits => return None,
    };
    let five_hour = pools
        .iter()
        .flat_map(icon_windows)
        .filter(|window| window.label == Label::FiveHour)
        .map(|window| window.left_pct)
        .max();
    five_hour.or_else(|| pools.iter().filter_map(pool_value).max())
}

pub fn is_low_pct(pct: u8) -> bool {
    (1..=14).contains(&pct)
}

pub fn is_low_balance(cents: u32, available: bool) -> bool {
    cents < 100 || !available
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

pub fn balance_text(cents: u32) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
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
        Quota::Balance { cents, .. } => Some(format!("{name} {} left", balance_text(*cents))),
        Quota::NoPlanLimits => Some(format!("{name} API key, no plan limits")),
    }
}

pub fn accessibility_label(rows: &[Row], now: SystemTime) -> String {
    if rows.is_empty() {
        return "AI Quota: No supported tools found".to_string();
    }
    let mut parts = Vec::with_capacity(rows.len());
    for row in rows {
        if row.last_good.is_none() {
            parts.push(format!("{} not read yet", row.vendor.name()));
            continue;
        }
        let Some(phrase) = row_phrase(row) else {
            parts.push(format!("{} not read yet", row.vendor.name()));
            continue;
        };
        let reading = row.last_good.as_ref().unwrap();
        let stale = is_stale(reading.read_at, now) && !matches!(reading.quota, Quota::NoPlanLimits);
        if stale {
            parts.push(format!(
                "{phrase}, last read {}",
                hhmm(unix_seconds(reading.read_at))
            ));
        } else {
            parts.push(phrase);
        }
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
        };
        assert_eq!(vendor_value(&quota), Some(95));
        assert_eq!(
            vendor_value(&Quota::Balance {
                cents: 301,
                available: true
            }),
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
        assert!(!is_low_balance(100, true));
        assert!(is_low_balance(99, true));
        assert!(is_low_balance(1000, false));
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
    fn balance_is_formatted_in_cents() {
        assert_eq!(balance_text(301), "$3.01");
        assert_eq!(balance_text(0), "$0.00");
        assert_eq!(balance_text(42), "$0.42");
        assert_eq!(balance_text(123456), "$1234.56");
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
                    Quota::Balance {
                        cents: 301,
                        available: true,
                    },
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
            "AI Quota: No supported tools found"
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
}
