use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::model::{Activity, Label, Pool, ProbeError, Quota, Reset, Window};
use crate::probe::{ProbeEnv, ProbeInput, ProbeSpec, TIMEOUT};
use crate::timefmt::{local_minute, parse_rfc3339};

fn failed(reason: &str) -> ProbeError {
    ProbeError::Failed(reason.to_string())
}

/// "Gemini Models" and "Gemini MODELS" both become "Gemini".
fn pool_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.to_lowercase().ends_with(" models") {
        trimmed[..trimmed.len() - " models".len()]
            .trim_end()
            .to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn parse(bytes: &[u8]) -> Result<Quota, ProbeError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| failed("Antigravity output is not JSON"))?;

    if let Some(status) = value.get("status").and_then(Value::as_str) {
        if !status.eq_ignore_ascii_case("success") {
            return Err(failed("Antigravity did not return a usage report"));
        }
    }

    let groups = value
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .ok_or_else(|| failed("Antigravity output has no usage groups"))?;

    let mut pools = Vec::with_capacity(groups.len());
    for group in groups {
        let name = group
            .get("name")
            .and_then(Value::as_str)
            .map(pool_name)
            .filter(|name| !name.is_empty());

        let mut five_hour: Option<Window> = None;
        let mut week: Option<Window> = None;
        let buckets = group
            .get("buckets")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for bucket in buckets {
            // A disabled bucket still reports a full fraction, so check it first.
            if bucket
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let label = match bucket.get("window").and_then(Value::as_str) {
                Some("5h") => Label::FiveHour,
                Some("weekly") => Label::Week,
                _ => continue,
            };
            let fraction = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .ok_or_else(|| failed("an Antigravity window has no remaining fraction"))?;
            // Outside 0..=1 is impossible; 0.001 of float noise is tolerated.
            if !(-0.001..=1.001).contains(&fraction) {
                return Err(failed("an Antigravity window is outside 0 to 1"));
            }
            let left_pct = crate::model::left_from_fraction(fraction)
                .ok_or_else(|| failed("an Antigravity window has an unreadable fraction"))?;
            let resets = match bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339)
            {
                Some(at) => Reset::At(at),
                None => Reset::Unknown,
            };
            let window = Window {
                label,
                left_pct,
                resets,
                in_icon: true,
            };
            // The JSON lists weekly first; the menu wants 5-hour first.
            match window.label {
                Label::FiveHour => {
                    if five_hour.is_some() {
                        return Err(failed("an Antigravity group has two 5-hour windows"));
                    }
                    five_hour = Some(window);
                }
                Label::Week => {
                    if week.is_some() {
                        return Err(failed("an Antigravity group has two weekly windows"));
                    }
                    week = Some(window);
                }
                _ => {}
            }
        }

        let mut windows = Vec::with_capacity(2);
        if let Some(window) = five_hour {
            windows.push(window);
        }
        if let Some(window) = week {
            windows.push(window);
        }
        if !windows.is_empty() {
            pools.push(Pool { name, windows });
        }
    }

    if pools.is_empty() {
        return Err(failed("Antigravity reported no active windows"));
    }

    Ok(Quota::Pools {
        pools,
        reset_credit: None,
        extra_credits: None,
    })
}

/// Every saved conversation, oldest first: `--sort age` lists the newest last,
/// so a limit would cut off the ones this counts.
pub fn activity_spec(program: &Path, env: &ProbeEnv) -> ProbeSpec {
    let args = ["conversations", "list", "--limit", "0", "--sort", "age"];
    ProbeSpec {
        program: program.to_path_buf(),
        args: args.iter().map(OsString::from).collect(),
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Null,
        timeout: Duration::from_secs(10),
    }
}

/// About 120 bytes a conversation, so this holds many thousands.
pub const ACTIVITY_CAP: usize = 2 * 1024 * 1024;

fn is_uuid(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, &byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn is_date(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, &byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

fn is_time(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 5 && bytes[2] == b':' && [0, 1, 3, 4].iter().all(|&i| bytes[i].is_ascii_digit())
}

/// When a conversation row was last modified, as local "YYYY-MM-DD HH:MM". Only
/// the id, size and time columns are read; the title after them never is.
fn modified(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace();
    if !is_uuid(tokens.next()?) {
        return None;
    }
    // The size is a number and a unit, "896.0 KB".
    let mut tokens = tokens.skip(2);
    let (date, time) = (tokens.next()?, tokens.next()?);
    (is_date(date) && is_time(time)).then(|| format!("{date} {time}"))
}

/// Conversations modified in the 24 hours before `now`, from the
/// `conversations list` table. `None` when the output is not that table.
pub fn parse_activity(bytes: &[u8], now: i64) -> Option<Activity> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text
        .lines()
        .any(|line| line.trim_start().starts_with("Saved conversations:"))
    {
        return None;
    }
    let since = local_minute(now - 24 * 60 * 60);
    let sessions = text
        .lines()
        .filter_map(modified)
        .filter(|at| *at >= since)
        .count();
    Some(Activity {
        sessions: u32::try_from(sessions).ok()?,
        more: false,
        requests: None,
    })
}

pub fn spec(program: &Path, env: &ProbeEnv) -> ProbeSpec {
    ProbeSpec {
        program: program.to_path_buf(),
        args: vec![OsString::from("usage"), OsString::from("--json")],
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Null,
        timeout: TIMEOUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{pool_value, vendor_value};

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_string() + name)
            .unwrap()
    }

    fn pools(quota: &Quota) -> &[Pool] {
        match quota {
            Quota::Pools { pools, .. } => pools,
            _ => panic!("expected pools, got {quota:?}"),
        }
    }

    #[test]
    fn real_output_is_read() {
        let quota = parse(&fixture("antigravity.json")).unwrap();
        let pools = pools(&quota);
        assert_eq!(pools.len(), 2);

        assert_eq!(pools[0].name.as_deref(), Some("Gemini"));
        let gemini = &pools[0].windows;
        assert_eq!(gemini.len(), 2);
        // 5-hour first, even though the JSON lists weekly first.
        assert_eq!(gemini[0].label, Label::FiveHour);
        assert_eq!(gemini[0].left_pct, 80);
        assert_eq!(gemini[0].resets, Reset::At(1_797_185_237));
        assert_eq!(gemini[1].label, Label::Week);
        assert_eq!(gemini[1].left_pct, 90);
        assert_eq!(gemini[1].resets, Reset::At(1_797_740_037));
        assert_eq!(pool_value(&pools[0]), Some(80));

        assert_eq!(pools[1].name.as_deref(), Some("Claude and GPT"));
        let third_party = &pools[1].windows;
        // The disabled 5-hour window is dropped.
        assert_eq!(third_party.len(), 1);
        assert_eq!(third_party[0].label, Label::Week);
        assert_eq!(third_party[0].left_pct, 0);
        assert_eq!(pool_value(&pools[1]), Some(0));

        // The bar shows the best 5-hour window: Gemini has one, the other pool does not.
        assert_eq!(vendor_value(&quota), Some(80));
    }

    #[test]
    fn disabled_windows_are_dropped_before_values_are_taken() {
        let quota = parse(&fixture("antigravity-disabled.json")).unwrap();
        let pools = pools(&quota);
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0].name.as_deref(), Some("Gemini"));
        assert_eq!(pools[0].windows.len(), 1);
        assert_eq!(pools[0].windows[0].label, Label::Week);
        // 0.001 of the window left is a real sliver, so it must not read 0%.
        assert_eq!(pools[0].windows[0].left_pct, 1);
        assert_eq!(pools[0].windows[0].resets, Reset::At(1_797_740_037));
    }

    #[test]
    fn a_broken_report_is_a_failed_read() {
        assert!(matches!(parse(b"not json"), Err(ProbeError::Failed(_))));
        assert!(matches!(
            parse(br#"{"status":"ERROR"}"#),
            Err(ProbeError::Failed(_))
        ));
        assert!(matches!(
            parse(br#"{"status":"SUCCESS","command":{"data":{"groups":[]}}}"#),
            Err(ProbeError::Failed(_))
        ));
        assert!(matches!(
            parse(br#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","disabled":true,"remaining_fraction":1}]}]}}}"#),
            Err(ProbeError::Failed(_))
        ));
    }

    #[test]
    fn an_enabled_window_without_a_usable_fraction_is_refused() {
        for body in [
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"weekly"}]}]}}}"#,
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"5h"}]}]}}}"#,
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"5h","remaining_fraction":"0.5"}]}]}}}"#,
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"5h","remaining_fraction":0.5},{"window":"weekly"}]}]}}}"#,
        ] {
            let error = parse(body.as_bytes()).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{body} gave {error:?}"
            );
        }
    }

    #[test]
    fn a_second_window_of_the_same_length_is_ambiguous() {
        for body in [
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"5h","remaining_fraction":0.5},{"window":"5h","remaining_fraction":0.4}]}]}}}"#,
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"weekly","remaining_fraction":0.5},{"window":"weekly","remaining_fraction":0.4}]}]}}}"#,
        ] {
            let error = parse(body.as_bytes()).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{body} gave {error:?}"
            );
        }
    }

    #[test]
    fn a_disabled_duplicate_does_not_count() {
        let body = br#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini","buckets":[{"window":"5h","disabled":true},{"window":"5h","remaining_fraction":0.5}]}]}}}"#;
        let quota = parse(body).unwrap();
        assert_eq!(pools(&quota)[0].windows.len(), 1);
        assert_eq!(pools(&quota)[0].windows[0].left_pct, 50);
    }

    #[test]
    fn an_impossible_fraction_is_refused() {
        for fraction in ["-0.01", "1.01", "-5", "2"] {
            let body = format!(
                r#"{{"status":"SUCCESS","command":{{"data":{{"groups":[{{"name":"Gemini","buckets":[{{"window":"5h","remaining_fraction":{fraction}}}]}}]}}}}}}"#
            );
            let error = parse(body.as_bytes()).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{fraction} gave {error:?}"
            );
        }
        // Float noise within 0.001 of the ends is still accepted.
        for (fraction, expected) in [("1.0005", 100), ("-0.0005", 0)] {
            let body = format!(
                r#"{{"status":"SUCCESS","command":{{"data":{{"groups":[{{"name":"Gemini","buckets":[{{"window":"5h","remaining_fraction":{fraction}}}]}}]}}}}}}"#
            );
            let quota = parse(body.as_bytes()).unwrap();
            assert_eq!(pools(&quota)[0].windows[0].left_pct, expected);
        }
    }

    #[test]
    fn pool_names_lose_the_models_suffix() {
        assert_eq!(pool_name("Gemini Models"), "Gemini");
        assert_eq!(pool_name("Gemini MODELS"), "Gemini");
        assert_eq!(pool_name("Claude and GPT models"), "Claude and GPT");
        assert_eq!(pool_name("Models"), "Models");
        assert_eq!(pool_name("Gemini"), "Gemini");
    }

    #[test]
    fn the_spec_runs_the_json_usage_command() {
        let env = ProbeEnv {
            home: std::path::PathBuf::from("/Users/user"),
            work_dir: std::path::PathBuf::from("/tmp/work"),
        };
        let spec = spec(Path::new("/usr/local/bin/agy"), &env);
        assert_eq!(
            spec.args,
            vec![OsString::from("usage"), OsString::from("--json")]
        );
        assert!(matches!(spec.input, ProbeInput::Null));
    }
}
