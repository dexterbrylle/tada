use std::ffi::OsString;
use std::path::Path;

use serde::Deserialize;
use serde_json::{value::RawValue, Value};

use crate::model::{Activity, Label, Pool, ProbeError, Quota, Reset, Window};
use crate::probe::{ProbeEnv, ProbeInput, ProbeSpec, TIMEOUT};
use crate::timefmt::parse_claude_when;

// The API-key output shape for Quota::NoPlanLimits is unverified: it is only
// known that the reply mentions an API key and contains no quota line.
pub const NOT_FREE: &str =
    "Claude reads are paused: the last one was not free. Restart Tada to try again.";

// The CLI saves this next to account details, so only the timestamp is taken.
const STATE_FILE: &str = ".claude.json";
const FRESH_SECS: i64 = 15 * 60;

#[derive(Deserialize)]
struct ClaudeState<'a> {
    #[serde(borrow, rename = "cachedUsageUtilization")]
    cache: &'a RawValue,
}

#[derive(Deserialize)]
struct UsageCache {
    #[serde(rename = "fetchedAtMs")]
    fetched_at_ms: f64,
}

/// Ignore unrelated account fields and discard parse errors without logging
/// file contents. Both levels must be named objects, never positional arrays.
fn fetched_at_ms(home: &Path) -> Option<f64> {
    let bytes = super::read_state_file(&home.join(STATE_FILE)).ok()?;
    if !super::starts_object(&bytes) {
        return None;
    }
    let state: ClaudeState = serde_json::from_slice(&bytes).ok()?;
    let cache = state.cache.get();
    if !cache.starts_with('{') {
        return None;
    }
    let usage: UsageCache = serde_json::from_str(cache).ok()?;
    Some(usage.fetched_at_ms)
}

/// The check exists because `claude -p /usage` without a network exits 0 and
/// repeats the numbers saved during an earlier online call. Shown as current,
/// those old numbers would never be dimmed with their real read time.
///
/// Returns the Unix second the numbers were fetched, or `now` when the saved
/// time is missing or unusable. A saved time older than 15 minutes means the
/// reply is only a repeat, so the last good numbers must stay instead.
fn decide(fetched_ms: Option<f64>, now: i64) -> Result<i64, ProbeError> {
    let Some(ms) = fetched_ms.filter(|ms| ms.is_finite() && *ms > 0.0) else {
        return Ok(now);
    };
    let fetched = ms as i64;
    let now_ms = now.saturating_mul(1000);
    if fetched > now_ms {
        // A clock that disagrees with the file must not make the app fail.
        return Ok(now);
    }
    if now_ms - fetched > FRESH_SECS * 1000 {
        return Err(failed("Claude repeated an old reading"));
    }
    Ok(fetched / 1000)
}

pub(crate) fn read_at(home: &Path, now: i64) -> Result<i64, ProbeError> {
    decide(fetched_at_ms(home), now)
}

fn failed(reason: &str) -> ProbeError {
    ProbeError::Failed(reason.to_string())
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

/// A plain percentage: digits with at most one decimal point, between 0 and 100.
/// Anything else is refused rather than guessed at.
fn parse_pct(text: &str) -> Option<f64> {
    let mut dots = 0;
    let mut digits = 0;
    for byte in text.bytes() {
        match byte {
            b'0'..=b'9' => digits += 1,
            b'.' => {
                dots += 1;
                if dots > 1 {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if digits == 0 {
        return None;
    }
    let value: f64 = text.parse().ok()?;
    if (0.0..=100.0).contains(&value) {
        Some(value)
    } else {
        None
    }
}

/// Reads " 16% used · 3h 19m of 5h · resets Dec 14 at 12am (Asia/Manila)".
/// Only "N% used" is a number; the rest of the line must be empty or start a
/// `·`-separated segment.
fn parse_tail(rest: &str, now: i64) -> Option<(f64, Reset)> {
    let rest = rest.trim_start();
    let (percent, after) = rest.split_once('%')?;
    let used = parse_pct(percent)?;
    let after = after.strip_prefix(' ')?.strip_prefix("used")?;
    if after.chars().next().is_some_and(|ch| ch.is_alphanumeric()) {
        return None;
    }
    let after = after.trim();
    let resets = if after.is_empty() {
        Reset::Unknown
    } else {
        let segments = after.strip_prefix('·')?;
        let mut reset = Reset::Unknown;
        for segment in segments.split('·') {
            let Some(when) = segment.trim().strip_prefix("resets ") else {
                continue;
            };
            let when = when.trim();
            reset = if when.is_empty() {
                Reset::Unknown
            } else {
                match parse_claude_when(when, now) {
                    Some(at) => Reset::At(at),
                    None => Reset::Text(when.to_string()),
                }
            };
            break;
        }
        reset
    };
    Some((used, resets))
}

pub fn parse(bytes: &[u8], now: i64) -> Result<Quota, ProbeError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| failed("Claude output is not JSON"))?;
    let object = value
        .as_object()
        .ok_or_else(|| failed("Claude output is not a JSON object"))?;

    // Check that the read stayed free before trusting anything it says, even
    // when the rest of the reply is missing or broken.
    let turns = number(object.get("num_turns"));
    let cost = number(object.get("total_cost_usd"));
    if turns.is_some_and(|turns| turns > 0.0) || cost.is_some_and(|cost| cost > 0.0) {
        return Err(ProbeError::NotFree(NOT_FREE.to_string()));
    }
    let _turns = turns.ok_or_else(|| failed("no num_turns in reply"))?;
    let _cost = cost.ok_or_else(|| failed("no total_cost_usd in reply"))?;
    if object.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(failed("Claude reported an error"));
    }

    let result = object
        .get("result")
        .and_then(Value::as_str)
        .ok_or_else(|| failed("no usage text in reply"))?;

    let mut session: Option<(f64, Reset)> = None;
    let mut week: Option<(f64, Reset)> = None;
    let mut extras: Vec<(String, f64, Reset)> = Vec::new();

    // Everything from "What's contributing" down is not part of the reading.
    let visible = result
        .lines()
        .take_while(|line| !line.trim().starts_with("What's contributing"))
        .collect::<Vec<_>>()
        .join("\n");

    for line in visible.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Current session:") {
            if session.is_some() {
                return Err(failed("more than one session line in the usage text"));
            }
            session = Some(
                parse_tail(rest, now)
                    .ok_or_else(|| failed("could not read the session percent"))?,
            );
        } else if let Some(rest) = line.strip_prefix("Current week (all models):") {
            if week.is_some() {
                return Err(failed("more than one all-models line in the usage text"));
            }
            week = Some(
                parse_tail(rest, now).ok_or_else(|| failed("could not read the weekly percent"))?,
            );
        } else if let Some(rest) = line.strip_prefix("Current week (") {
            // An extra window is shown in the menu but left out of the icon, and
            // a line this parser does not understand is skipped.
            let Some((label, tail)) = rest.split_once("):") else {
                continue;
            };
            if let Some((used, resets)) = parse_tail(tail, now) {
                extras.push((label.trim().to_string(), used, resets));
            }
        }
    }

    if session.is_none() && week.is_none() && extras.is_empty() {
        let lower = visible.to_lowercase();
        if lower.contains("api key") || lower.contains("api usage billing") {
            return Ok(Quota::NoPlanLimits);
        }
    }

    let session = session.ok_or_else(|| failed("no session line in the usage text"))?;
    let week = week.ok_or_else(|| failed("no all-models weekly line in the usage text"))?;

    let window =
        |label: Label, (used, resets): (f64, Reset), in_icon: bool| -> Result<Window, ProbeError> {
            let left_pct = crate::model::left_from_used(used)
                .ok_or_else(|| failed("the usage percent is not a number"))?;
            Ok(Window {
                label,
                left_pct,
                resets,
                in_icon,
            })
        };

    let mut windows = vec![
        window(Label::FiveHour, session, true)?,
        window(Label::Week, week, true)?,
    ];
    for (label, used, resets) in extras {
        windows.push(window(Label::Other(label), (used, resets), false)?);
    }

    Ok(Quota::Pools {
        pools: vec![Pool {
            name: None,
            windows,
        }],
        reset_credit: None,
        extra_credits: None,
    })
}

fn count(text: &str) -> Option<u32> {
    let digits: String = text.chars().filter(|ch| *ch != ',').collect();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The "Last 24h · 65 requests · 6 sessions" line at the end of the usage
/// reply, which Claude counts for this Mac only. `None` when the reply is not
/// a free reading or has no such line.
pub fn activity(bytes: &[u8]) -> Option<Activity> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let object = value.as_object()?;
    if number(object.get("num_turns"))? != 0.0 || number(object.get("total_cost_usd"))? != 0.0 {
        return None;
    }
    let result = object.get("result")?.as_str()?;
    let line = result
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("Last 24h"))?;
    let mut sessions = None;
    let mut requests = None;
    for segment in line.split('·').map(str::trim) {
        let Some((number, word)) = segment.split_once(' ') else {
            continue;
        };
        match word.trim() {
            "session" | "sessions" => sessions = Some(count(number)?),
            "request" | "requests" => requests = Some(count(number)?),
            _ => {}
        }
    }
    Some(Activity {
        sessions: sessions?,
        more: false,
        requests,
    })
}

pub fn spec(program: &Path, env: &ProbeEnv) -> ProbeSpec {
    let args = [
        "-p",
        "/usage",
        "--output-format",
        "json",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--setting-sources",
        "",
    ];
    ProbeSpec {
        program: program.to_path_buf(),
        args: args.iter().map(OsString::from).collect(),
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Null,
        timeout: TIMEOUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_186_000; // 2026-12-13T18:20:00Z

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_string() + name)
            .unwrap()
    }

    fn windows(quota: &Quota) -> &[Window] {
        match quota {
            Quota::Pools { pools, .. } => &pools[0].windows,
            _ => panic!("expected pools, got {quota:?}"),
        }
    }

    #[test]
    fn real_output_is_read() {
        let quota = parse(&fixture("claude.json"), NOW).unwrap();
        let windows = windows(&quota);
        assert_eq!(windows.len(), 2, "the usage notes below must be ignored");
        assert_eq!(windows[0].label, Label::FiveHour);
        assert_eq!(windows[0].left_pct, 84);
        assert!(windows[0].in_icon);
        assert_eq!(windows[0].resets, Reset::At(1_797_177_600));
        assert_eq!(windows[1].label, Label::Week);
        assert_eq!(windows[1].left_pct, 97);
        assert!(windows[1].in_icon);
        assert_eq!(windows[1].resets, Reset::At(1_797_613_200));
        match &quota {
            Quota::Pools { reset_credit, .. } => assert_eq!(*reset_credit, None),
            _ => unreachable!(),
        }
    }

    #[test]
    fn changed_wording_is_a_failed_read() {
        let error = parse(&fixture("claude-changed-wording.json"), NOW).unwrap_err();
        assert!(matches!(error, ProbeError::Failed(_)), "{error:?}");
    }

    #[test]
    fn a_paid_read_stops_claude() {
        let error = parse(&fixture("claude-not-free.json"), NOW).unwrap_err();
        assert_eq!(error, ProbeError::NotFree(NOT_FREE.to_string()));
    }

    #[test]
    fn an_api_key_has_no_plan_limits() {
        assert_eq!(
            parse(&fixture("claude-api-key.json"), NOW).unwrap(),
            Quota::NoPlanLimits
        );
    }

    #[test]
    fn a_missing_counter_is_a_failed_read() {
        let body = br#"{"is_error":false,"total_cost_usd":0,"result":"Current session: 1% used"}"#;
        assert!(matches!(parse(body, NOW), Err(ProbeError::Failed(_))));
        let body = br#"{"is_error":false,"num_turns":0,"result":"Current session: 1% used"}"#;
        assert!(matches!(parse(body, NOW), Err(ProbeError::Failed(_))));
    }

    #[test]
    fn an_error_reply_is_a_failed_read() {
        let body = br#"{"is_error":true,"num_turns":0,"total_cost_usd":0,"result":"Current session: 1% used"}"#;
        assert!(matches!(parse(body, NOW), Err(ProbeError::Failed(_))));
        assert!(matches!(
            parse(b"not json", NOW),
            Err(ProbeError::Failed(_))
        ));
    }

    #[test]
    fn a_bad_percent_is_refused_rather_than_guessed() {
        for text in [
            "Current session: 120% used",
            "Current session: -5% used",
            "Current session: lots% used",
            "Current session: 1e2% used",
        ] {
            let body = format!(
                r#"{{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"{text}\nCurrent week (all models): 3% used"}}"#
            );
            let error = parse(body.as_bytes(), NOW).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{text} gave {error:?}"
            );
        }
    }

    #[test]
    fn only_used_after_the_label_is_a_number() {
        for text in [
            "Current session: 84% left",
            "Current session: 84% usedness",
            "Current session: 84% used but more",
            "Current session: 84% used, resets Dec 14 at 12am (Asia/Manila)",
            "Current session: 84 percent used",
        ] {
            let body = format!(
                r#"{{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"{text}\nCurrent week (all models): 3% used"}}"#
            );
            let error = parse(body.as_bytes(), NOW).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{text} gave {error:?}"
            );
        }
    }

    #[test]
    fn the_reset_is_only_a_dot_separated_resets_segment() {
        let body = r#"{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"Current session: 16% used · 3h 19m of 5h · resets Dec 14 at 12am (Asia/Manila)\nCurrent week (all models): 3% used · day 2 of 7 · resets Dec 19 at 1am (Asia/Manila)"}"#.as_bytes();
        let quota = parse(body, NOW).unwrap();
        assert_eq!(windows(&quota)[0].resets, Reset::At(1_797_177_600));
        assert_eq!(windows(&quota)[1].resets, Reset::At(1_797_613_200));
    }

    #[test]
    fn a_paid_read_stops_claude_even_when_the_reply_is_broken() {
        for body in [
            r#"{"is_error":true,"num_turns":1,"result":"Current session: 16% used"}"#,
            r#"{"is_error":true,"total_cost_usd":0.5}"#,
            r#"{"num_turns":1}"#,
            r#"{"total_cost_usd":0.1,"result":42}"#,
        ] {
            let error = parse(body.as_bytes(), NOW).unwrap_err();
            assert_eq!(error, ProbeError::NotFree(NOT_FREE.to_string()), "{body}");
        }
    }

    #[test]
    fn duplicate_session_or_all_models_lines_are_refused() {
        for text in [
            "Current session: 1% used\nCurrent session: 2% used\nCurrent week (all models): 3% used",
            "Current session: 1% used\nCurrent week (all models): 3% used\nCurrent week (all models): 4% used",
        ] {
            let body = format!(
                r#"{{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"{text}"}}"#
            );
            let error = parse(body.as_bytes(), NOW).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{text} gave {error:?}"
            );
        }
    }

    #[test]
    fn text_below_the_usage_note_cannot_claim_an_api_key() {
        let body = r#"{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"No quota lines here\nWhat's contributing to your usage?\nYou are using an API key"}"#.as_bytes();
        let error = parse(body, NOW).unwrap_err();
        assert!(matches!(error, ProbeError::Failed(_)), "{error:?}");
    }

    #[test]
    fn a_decimal_percent_is_read() {
        let body = br#"{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"Current session: 16.5% used\nCurrent week (all models): 3% used"}"#;
        let quota = parse(body, NOW).unwrap();
        assert_eq!(windows(&quota)[0].left_pct, 84);
    }

    #[test]
    fn extra_week_lines_are_shown_but_kept_out_of_the_icon() {
        let body = r#"{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"Current session: 16% used · resets Dec 14 at 12am (Asia/Manila)\nCurrent week (all models): 3% used · resets Dec 19 at 1am (Asia/Manila)\nCurrent week (Fable): 42% used · resets Dec 18 at 9pm (Asia/Manila)\nCurrent week (Broken): nope\n\nWhat's contributing to your usage?\nCurrent week (Ghost): 1% used"}"#.as_bytes();
        let quota = parse(body, NOW).unwrap();
        let windows = windows(&quota);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[2].label, Label::Other("Fable".to_string()));
        assert_eq!(windows[2].left_pct, 58);
        assert!(!windows[2].in_icon);
        assert_eq!(windows[0].resets, Reset::At(1_797_177_600));
    }

    #[test]
    fn a_missing_reset_stays_unknown() {
        let body = br#"{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"Current session: 16% used\nCurrent week (all models): 3% used"}"#;
        let quota = parse(body, NOW).unwrap();
        assert_eq!(windows(&quota)[0].resets, Reset::Unknown);
    }

    #[test]
    fn an_unparseable_reset_keeps_its_text() {
        let body = r#"{"is_error":false,"num_turns":0,"total_cost_usd":0,"result":"Current session: 16% used · resets soon-ish\nCurrent week (all models): 3% used · resets Dec 19 at 1am (Asia/Manila)"}"#.as_bytes();
        let quota = parse(body, NOW).unwrap();
        assert_eq!(
            windows(&quota)[0].resets,
            Reset::Text("soon-ish".to_string())
        );
    }

    #[test]
    fn the_spec_keeps_the_exact_flags() {
        let env = ProbeEnv {
            home: std::path::PathBuf::from("/Users/user"),
            work_dir: std::path::PathBuf::from("/tmp/work"),
        };
        let spec = spec(Path::new("/usr/local/bin/claude"), &env);
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "-p",
                "/usage",
                "--output-format",
                "json",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--setting-sources",
                "",
            ]
        );
        assert_eq!(spec.timeout, TIMEOUT);
        assert!(matches!(spec.input, ProbeInput::Null));
    }

    fn temp_home(tag: &str) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!(
            "ai-quota-claude-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    fn save_state(home: &Path, body: &str) {
        std::fs::write(home.join(".claude.json"), body).unwrap();
    }

    fn state_with(ms: i64) -> String {
        format!(r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{ms}}}}}"#)
    }

    #[test]
    fn a_fresh_saved_time_becomes_the_read_time() {
        let home = temp_home("fresh");
        let fetched = NOW - 5 * 60;
        save_state(&home, &state_with(fetched * 1000));
        assert_eq!(read_at(&home, NOW), Ok(fetched));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn exactly_fifteen_minutes_is_still_fresh() {
        let home = temp_home("fifteen");
        let fetched = NOW - 15 * 60;
        save_state(&home, &state_with(fetched * 1000));
        assert_eq!(read_at(&home, NOW), Ok(fetched));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn just_over_fifteen_minutes_is_a_repeat() {
        let home = temp_home("old");
        let fetched = NOW - 15 * 60 - 1;
        save_state(&home, &state_with(fetched * 1000));
        assert_eq!(
            read_at(&home, NOW),
            Err(failed("Claude repeated an old reading"))
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[ignore = "release timing of the saved timestamp read"]
    fn saved_time_benchmark() {
        let home = temp_home("saved-time-bench");
        let padding = "x".repeat(4 * 1024 * 1024);
        let ms = (NOW - 60) * 1000;
        save_state(
            &home,
            &format!(r#"{{"other":"{padding}","cachedUsageUtilization":{{"fetchedAtMs":{ms}}}}}"#),
        );
        let mut samples = Vec::new();
        for _ in 0..31 {
            let start = std::time::Instant::now();
            assert_eq!(read_at(&home, NOW), Ok(NOW - 60));
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        println!("Claude timestamp, 4 MiB  {:?}", samples[15]);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_missing_state_file_keeps_the_reading_current() {
        let home = temp_home("missing");
        assert_eq!(read_at(&home, NOW), Ok(NOW));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_unusable_saved_time_keeps_the_reading_current() {
        let nested = format!(
            r#"{{"other":{{"cachedUsageUtilization":{{"fetchedAtMs":{}}}}}}}"#,
            (NOW - 60 * 60) * 1000
        );
        for (tag, body) in [
            (
                "empty-cache",
                r#"{"cachedUsageUtilization":{}}"#.to_string(),
            ),
            (
                "string",
                r#"{"cachedUsageUtilization":{"fetchedAtMs":"1797180000000"}}"#.to_string(),
            ),
            ("broken", r#"{"cachedUsageUtilization":"#.to_string()),
            ("zero", state_with(0)),
            ("nested", nested),
            ("array-root", r#"[{"fetchedAtMs":1000}]"#.to_string()),
            (
                "array-cache",
                r#"{"cachedUsageUtilization":[1000]}"#.to_string(),
            ),
            ("trailing-data", format!("{} invalid", state_with(1000))),
        ] {
            let home = temp_home(tag);
            save_state(&home, &body);
            assert_eq!(read_at(&home, NOW), Ok(NOW), "{tag}");
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn a_saved_time_in_the_future_keeps_the_reading_current() {
        let home = temp_home("future");
        save_state(&home, &state_with((NOW + 60) * 1000));
        assert_eq!(read_at(&home, NOW), Ok(NOW));
        let _ = std::fs::remove_dir_all(&home);
    }
}
