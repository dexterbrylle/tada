mod common;

use std::ffi::OsString;
use std::path::PathBuf;

use ai_quota::model::*;
use ai_quota::probe::{ProbeEnv, TIMEOUT};
use ai_quota::vendors::claude::{parse, spec};
use common::*;
use serde_json::{json, Value};

const NOW: i64 = 1_797_170_400; // 2026-12-13T14:00:00Z
const PAUSED: &str =
    "Claude reads are paused: the last one was not free. Restart Tada to try again.";

const REAL: &[u8] = include_bytes!("fixtures/claude.json");
const NOT_FREE: &[u8] = include_bytes!("fixtures/claude-not-free.json");
const CHANGED: &[u8] = include_bytes!("fixtures/claude-changed-wording.json");
const API_KEY: &[u8] = include_bytes!("fixtures/claude-api-key.json");

const SESSION: &str = "Current session: 16% used · 3h 19m of 5h · resets Dec 14 at 12am (Asia/Manila)";
const WEEK: &str =
    "Current week (all models): 3% used · day 2 of 7 · resets Dec 19 at 1am (Asia/Manila)";

fn doc() -> Value {
    serde_json::from_slice(REAL).unwrap()
}

fn bytes(d: &Value) -> Vec<u8> {
    serde_json::to_vec(d).unwrap()
}

fn with(key: &str, value: Value) -> Vec<u8> {
    let mut d = doc();
    d[key] = value;
    bytes(&d)
}

fn without(key: &str) -> Value {
    let mut d = doc();
    d.as_object_mut().unwrap().remove(key).unwrap();
    d
}

fn run(result: &str) -> Result<Quota, ProbeError> {
    parse(&with("result", json!(result)), NOW)
}

fn windows(q: Result<Quota, ProbeError>) -> Vec<Window> {
    match q {
        Ok(Quota::Pools {
            pools,
            reset_credit: None,
            extra_credits: None,
        }) => {
            pools.into_iter().flat_map(|p| p.windows).collect()
        }
        other => panic!("expected pools, got {other:?}"),
    }
}

fn find(ws: &[Window], label: Label) -> Window {
    let found: Vec<_> = ws.iter().filter(|w| w.label == label).collect();
    assert_eq!(found.len(), 1, "{label:?} in {ws:?}");
    found[0].clone()
}

fn session_at() -> Reset {
    Reset::At(utc(2026, 12, 13, 16, 0, 0))
}

fn week_at() -> Reset {
    Reset::At(utc(2026, 12, 18, 17, 0, 0))
}

fn assert_real_numbers(ws: &[Window]) {
    assert_eq!(ws.len(), 2, "{ws:?}");
    assert_eq!(find(ws, Label::FiveHour), window(Label::FiveHour, 84, session_at(), true));
    assert_eq!(find(ws, Label::Week), window(Label::Week, 97, week_at(), true));
}

#[test]
fn real_output() {
    assert_real_numbers(&windows(parse(REAL, NOW)));
}

#[test]
fn not_free_wins_over_everything() {
    let want = Err(ProbeError::NotFree(PAUSED.into()));
    assert_eq!(parse(NOT_FREE, NOW), want);
    assert_eq!(parse(&with("num_turns", json!(1)), NOW), want);
    assert_eq!(parse(&with("total_cost_usd", json!(0.000001)), NOW), want);
    for (key, value) in [("is_error", json!(true)), ("result", json!("gibberish"))] {
        let mut d = doc();
        d["num_turns"] = json!(2);
        d[key] = value;
        assert_eq!(parse(&bytes(&d), NOW), want);
    }
    let mut d = without("num_turns");
    d["total_cost_usd"] = json!(0.5);
    assert_eq!(parse(&bytes(&d), NOW), want);
}

#[test]
fn missing_cost_or_turns_fails() {
    for key in ["num_turns", "total_cost_usd"] {
        assert_failed(parse(&bytes(&without(key)), NOW));
    }
}

#[test]
fn bad_replies_fail() {
    assert_failed(parse(&with("is_error", json!(true)), NOW));
    assert_failed(parse(b"", NOW));
    assert_failed(parse(b"not json", NOW));
    assert_failed(parse(&REAL[..REAL.len() / 2], NOW));
    assert_failed(parse(&bytes(&without("result")), NOW));
}

#[test]
fn both_main_lines_are_required() {
    assert_failed(run(SESSION));
    assert_failed(run(WEEK));
    assert_failed(run(""));
}

#[test]
fn changed_wording_never_gives_a_number() {
    assert_failed(parse(CHANGED, NOW));
    for session in [
        "Current session: 84% left · resets Dec 14 at 12am (Asia/Manila)",
        "Current session: 16 percent used",
        "Current session: used 16%",
        "Current 5-hour window: 16% used",
        "Current session - 16% used",
        "Current session: 16/100 used",
        "Current session: about 16% used",
        "Current session: N/A",
    ] {
        assert_failed(run(&format!("{session}\n{WEEK}")));
    }
    for week in [
        "Current week (every model): 3% used",
        "This week (all models): 3% used",
        "Current week (all models): 97% remaining",
    ] {
        assert_failed(run(&format!("{SESSION}\n{week}")));
    }
}

#[test]
fn percent_out_of_range_or_not_a_number_fails() {
    for bad in ["101", "100.5", "-5", "1,5", "NaN", "inf", "abc", "", "1e1000"] {
        assert_failed(run(&format!("Current session: {bad}% used\n{WEEK}")));
        assert_failed(run(&format!("{SESSION}\nCurrent week (all models): {bad}% used")));
    }
}

#[test]
fn integer_and_decimal_percent() {
    for (used, left) in [("0", 100), ("100", 0), ("16.4", 84), ("99.9", 1)] {
        let ws = windows(run(&format!("Current session: {used}% used\n{WEEK}")));
        assert_eq!(find(&ws, Label::FiveHour).left_pct, left, "{used}% used");
    }
}

#[test]
fn reset_part_may_be_absent() {
    let ws = windows(run(
        "Current session: 16% used\nCurrent week (all models): 3% used · day 2 of 7",
    ));
    assert_eq!(find(&ws, Label::FiveHour).resets, Reset::Unknown);
    assert_eq!(find(&ws, Label::Week).resets, Reset::Unknown);
}

#[test]
fn unreadable_reset_is_kept_as_text() {
    for when in ["sometime next week", "Dec 14 at 12am (Mars/Olympus)"] {
        let ws = windows(run(&format!("Current session: 16% used · resets {when}\n{WEEK}")));
        let w = find(&ws, Label::FiveHour);
        assert_eq!(w.resets, Reset::Text(when.into()));
        assert_eq!(w.left_pct, 84);
    }
}

#[test]
fn other_week_lines_stay_out_of_the_icon() {
    let ws = windows(run(&format!(
        "{SESSION}\n{WEEK}\nCurrent week (Opus): 40% used · resets Dec 19 at 1am (Asia/Manila)"
    )));
    assert_eq!(ws.len(), 3);
    let other = Label::Other("Opus".into());
    assert_eq!(find(&ws, other.clone()), window(other, 60, week_at(), false));
}

#[test]
fn unparsable_extra_week_line_is_skipped() {
    for extra in [
        "Current week (Opus): plenty used",
        "Current week (Opus): 140% used",
        "Current week (Opus)",
    ] {
        assert_real_numbers(&windows(run(&format!("{SESSION}\n{WEEK}\n{extra}"))));
    }
}

const FAKE_BELOW: &str = "Current session: 99% used · resets Dec 14 at 3pm (Asia/Manila)\n\
Current week (all models): 99% used\nCurrent week (Opus): 50% used\nYou are using an API key";

#[test]
fn text_below_whats_contributing_is_ignored() {
    let marker = "What's contributing to your usage?";
    assert_real_numbers(&windows(run(&format!(
        "{SESSION}\n{WEEK}\n\n{marker}\n{FAKE_BELOW}"
    ))));
    assert_failed(run(&format!("Nothing here\n\n{marker}\n{FAKE_BELOW}")));
    assert_failed(run(&format!("{SESSION}\n\n{marker}\n{WEEK}")));
}

#[test]
fn api_key_account_has_no_plan_limits() {
    assert_eq!(parse(API_KEY, NOW), Ok(Quota::NoPlanLimits));
    assert_eq!(run("Your account uses api usage BILLING"), Ok(Quota::NoPlanLimits));
    assert_eq!(run("Signed in with an Api Key"), Ok(Quota::NoPlanLimits));
    // A quota line rules it out.
    assert_failed(run(&format!("You are using an API key\n{SESSION}")));
    assert_real_numbers(&windows(run(&format!("API key\n{SESSION}\n{WEEK}"))));
    let mut d: Value = serde_json::from_slice(API_KEY).unwrap();
    d["is_error"] = json!(true);
    assert_failed(parse(&bytes(&d), NOW));
}

#[test]
fn command_is_exactly_the_spec_one() {
    let env = ProbeEnv {
        home: PathBuf::from("/nonexistent/home"),
        work_dir: PathBuf::from("/nonexistent/work"),
    };
    let program = PathBuf::from("/nonexistent/bin/claude");
    let s = spec(&program, &env);
    let want: Vec<OsString> = [
        "-p",
        "/usage",
        "--output-format",
        "json",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--setting-sources",
        "",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    assert_eq!(s.args, want);
    assert_eq!(s.program, program);
    assert_eq!(s.work_dir, env.work_dir);
    assert_eq!(s.timeout, TIMEOUT);
}

// ---------------------------------------------------------------- last 24 hours

fn counts(result: &str) -> Option<Activity> {
    ai_quota::vendors::claude::activity(&with("result", json!(result)))
}

#[test]
fn the_last_24h_line_gives_sessions_and_requests() {
    assert_eq!(
        ai_quota::vendors::claude::activity(REAL),
        Some(Activity {
            sessions: 6,
            more: false,
            requests: Some(65),
        })
    );
    assert_eq!(
        counts("Last 24h · 1 request · 1 session"),
        Some(Activity {
            sessions: 1,
            more: false,
            requests: Some(1),
        })
    );
    assert_eq!(
        counts("Last 24h · 1,204 requests · 31 sessions").map(|a| (a.sessions, a.requests)),
        Some((31, Some(1204)))
    );
    assert_eq!(
        counts("  Last 24h · 3 sessions").map(|a| (a.sessions, a.requests)),
        Some((3, None))
    );
}

#[test]
fn no_session_count_is_no_activity() {
    for result in [
        "Current session: 16% used",
        "Last 24h · 65 requests",
        "Last 24h · many requests · 6 sessions",
        "Last 24h · 65 requests · -6 sessions",
    ] {
        assert_eq!(counts(result), None, "{result}");
    }
}

#[test]
fn a_read_that_was_not_free_gives_no_activity() {
    assert_eq!(ai_quota::vendors::claude::activity(NOT_FREE), None);
    assert_eq!(ai_quota::vendors::claude::activity(b"not json"), None);
}
