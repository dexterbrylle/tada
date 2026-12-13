use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{balance_text, error_line, Quota, Row};
use crate::refresh::{self, Event, Refresher, Trigger};
use crate::timefmt::{credit_text, reset_text};

fn row_text(row: &Row, now: i64, out: &mut String) {
    out.push_str(row.vendor.name());
    out.push('\n');
    if let Some(reading) = &row.last_good {
        match &reading.quota {
            Quota::Pools {
                pools,
                reset_credit,
            } => {
                for pool in pools {
                    if let Some(name) = &pool.name {
                        out.push_str("  ");
                        out.push_str(name);
                        out.push('\n');
                    }
                    for window in &pool.windows {
                        let reset = reset_text(&window.resets, now);
                        let suffix = if reset.is_empty() {
                            String::new()
                        } else {
                            format!("  {reset}")
                        };
                        out.push_str(&format!(
                            "  {:<8} {}% left{suffix}\n",
                            window.label.text(),
                            window.left_pct
                        ));
                    }
                }
                if let Some(credit) = reset_credit {
                    out.push_str(&format!("  {}\n", credit_text(credit)));
                }
            }
            Quota::Balance { cents, available } => {
                let state = if *available { "" } else { " (not available)" };
                out.push_str(&format!("  {} left{state}\n", balance_text(*cents)));
            }
            Quota::NoPlanLimits => out.push_str("  API key, no plan limits\n"),
        }
    }
    if let Some(line) = error_line(row) {
        out.push_str(&format!("  {line}\n"));
    }
}

fn report(rows: &[Row], now: i64) -> String {
    if rows.is_empty() {
        return "No supported tools found.\n".to_string();
    }
    let mut out = String::new();
    for row in rows {
        row_text(row, now, &mut out);
    }
    out
}

pub fn run(home: PathBuf) -> i32 {
    let mut refresher = Refresher::new(home);
    let mut rows: Vec<Row> = Vec::new();
    let mut read_any = false;
    refresher.run_once(Trigger::Launch, &mut |event| {
        if let Event::Finished(_, Ok(_)) = &event {
            read_any = true;
        }
        refresh::apply(&mut rows, &event);
    });

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    print!("{}", report(&rows, now));

    if read_any {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Label, Pool, ProbeError, Quota, Reading, Reset, ResetCredit, Vendor, Window,
    };
    use std::time::{Duration, UNIX_EPOCH};

    fn window(label: Label, left_pct: u8) -> Window {
        Window {
            label,
            left_pct,
            resets: Reset::At(1_800_000_000),
            in_icon: true,
        }
    }

    #[test]
    fn the_report_lists_windows_values_and_resets() {
        let now = 1_799_990_000;
        let rows = vec![Row {
            vendor: Vendor::Claude,
            last_good: Some(Reading {
                quota: Quota::Pools {
                    pools: vec![Pool {
                        name: None,
                        windows: vec![window(Label::FiveHour, 84), window(Label::Week, 97)],
                    }],
                    reset_credit: None,
                },
                read_at: UNIX_EPOCH + Duration::from_secs(1_799_989_000),
            }),
            error: None,
        }];
        let text = report(&rows, now);
        assert!(text.starts_with("Claude\n"), "{text}");
        assert!(text.contains("5-hour   84% left  2h 46m"), "{text}");
        assert!(text.contains("Week     97% left  "), "{text}");
    }

    #[test]
    fn the_report_covers_balances_limits_credits_and_errors() {
        let now = 1_799_990_000;
        let rows = vec![
            Row {
                vendor: Vendor::Codex,
                last_good: Some(Reading {
                    quota: Quota::Pools {
                        pools: vec![Pool {
                            name: None,
                            windows: vec![window(Label::FiveHour, 1)],
                        }],
                        reset_credit: Some(ResetCredit {
                            count: 2,
                            expires_at: Some(1_800_000_000),
                        }),
                    },
                    read_at: UNIX_EPOCH,
                }),
                error: Some(ProbeError::Failed("no reply".into())),
            },
            Row {
                vendor: Vendor::Antigravity,
                last_good: Some(Reading {
                    quota: Quota::NoPlanLimits,
                    read_at: UNIX_EPOCH,
                }),
                error: None,
            },
            Row {
                vendor: Vendor::DeepSeek,
                last_good: Some(Reading {
                    quota: Quota::Balance {
                        cents: 42,
                        available: false,
                    },
                    read_at: UNIX_EPOCH,
                }),
                error: None,
            },
        ];
        let text = report(&rows, now);
        assert!(text.contains("2 free resets, expires"), "{text}");
        assert!(text.contains("Could not read Codex."), "{text}");
        assert!(text.contains("API key, no plan limits"), "{text}");
        assert!(text.contains("$0.42 left (not available)"), "{text}");
        assert_eq!(report(&[], now), "No supported tools found.\n");
    }
}
