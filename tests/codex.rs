mod common;

use std::ffi::OsString;
use std::path::PathBuf;

use ai_quota::model::*;
use ai_quota::probe::{ProbeEnv, ProbeInput, ProbeSpec, TIMEOUT};
use ai_quota::vendors::codex::{parse, spec};
use common::*;
use serde_json::{json, Value};

const REAL: &str = include_str!("fixtures/codex.jsonl");
const API_KEY: &[u8] = include_bytes!("fixtures/codex-api-key.jsonl");

fn value(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

/// The real stream with the result of request 2 changed.
fn with(change: impl FnOnce(&mut Value)) -> Result<Quota, ProbeError> {
    let mut lines: Vec<Value> = REAL.lines().map(value).collect();
    let reply = lines.iter_mut().find(|v| v["id"] == 2).unwrap();
    change(&mut reply["result"]);
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    parse(text.as_bytes())
}

fn five() -> Window {
    window(Label::FiveHour, 98, Reset::At(1797185231), true)
}

fn week() -> Window {
    window(Label::Week, 99, Reset::At(1797728594), true)
}

fn split(q: Result<Quota, ProbeError>) -> (Vec<Window>, Option<ResetCredit>) {
    match q {
        Ok(Quota::Pools {
            pools,
            reset_credit,
            extra_credits: None,
        }) => {
            assert_eq!(pools.len(), 1, "{pools:?}");
            (pools[0].windows.clone(), reset_credit)
        }
        other => panic!("expected pools, got {other:?}"),
    }
}

#[test]
fn real_output() {
    let (ws, credit) = split(parse(REAL.as_bytes()));
    assert_eq!(ws, vec![five(), week()]);
    assert_eq!(credit, Some(ResetCredit { count: 1, expires_at: Some(1798260596) }));
}

#[test]
fn windows_are_identified_by_duration() {
    let (ws, _) = split(with(|r| {
        let primary = r["rateLimits"]["primary"].clone();
        let secondary = r["rateLimits"]["secondary"].clone();
        r["rateLimits"]["primary"] = secondary;
        r["rateLimits"]["secondary"] = primary;
    }));
    assert_eq!(ws, vec![five(), week()]);
}

#[test]
fn other_durations_and_other_limit_maps_are_ignored() {
    let (ws, _) = split(with(|r| {
        r["rateLimits"]["primary"]["windowDurationMins"] = json!(60);
        r["rateLimitsByLimitId"]["codex"]["primary"]["usedPercent"] = json!(77);
    }));
    assert_eq!(ws, vec![week()]);
    let (ws, _) = split(with(|r| r["rateLimits"]["secondary"] = Value::Null));
    assert_eq!(ws, vec![five()]);
}

#[test]
fn neither_window_fails() {
    assert_failed(with(|r| {
        r["rateLimits"]["primary"]["windowDurationMins"] = json!(60);
        r["rateLimits"]["secondary"]["windowDurationMins"] = json!(1440);
    }));
    assert_failed(with(|r| {
        r.as_object_mut().unwrap().remove("rateLimits");
    }));
}

#[test]
fn used_percent_becomes_left() {
    let (ws, _) = split(with(|r| {
        r["rateLimits"]["primary"]["usedPercent"] = json!(100);
        r["rateLimits"]["secondary"]["usedPercent"] = json!(99.9);
    }));
    assert_eq!((ws[0].left_pct, ws[1].left_pct), (0, 1));
}

#[test]
fn no_reset_credit_when_none_available() {
    let (_, c) = split(with(|r| r["rateLimitResetCredits"]["availableCount"] = json!(0)));
    assert_eq!(c, None);
    let (_, c) = split(with(|r| {
        r.as_object_mut().unwrap().remove("rateLimitResetCredits");
    }));
    assert_eq!(c, None);
}

#[test]
fn reset_credit_expiry_is_the_earliest_available_one() {
    let (_, c) = split(with(|r| {
        r["rateLimitResetCredits"] = json!({"availableCount": 2, "credits": [
            {"id": "a", "status": "redeemed", "expiresAt": 1797000000},
            {"id": "b", "status": "available", "expiresAt": 1799000000},
            {"id": "c", "status": "available", "expiresAt": 1798000000},
        ]});
    }));
    assert_eq!(c, Some(ResetCredit { count: 2, expires_at: Some(1798000000) }));
    let (_, c) = split(with(|r| {
        r["rateLimitResetCredits"] = json!({"availableCount": 1, "credits": []});
    }));
    assert_eq!(c, Some(ResetCredit { count: 1, expires_at: None }));
}

#[test]
fn api_key_account_has_no_plan_limits() {
    assert_eq!(parse(API_KEY), Ok(Quota::NoPlanLimits));
}

#[test]
fn other_errors_and_missing_replies_fail() {
    assert_failed(parse(b"{\"id\":2,\"error\":{\"code\":-32000,\"message\":\"network down\"}}\n"));
    assert_failed(parse(b""));
    assert_failed(parse(b"not json\n"));
    let first = REAL.lines().next().unwrap();
    assert_failed(parse(format!("{first}\n").as_bytes()));
}

fn codex_spec() -> ProbeSpec {
    let env = ProbeEnv {
        home: PathBuf::from("/nonexistent/home"),
        work_dir: PathBuf::from("/nonexistent/work"),
    };
    spec(&PathBuf::from("/nonexistent/bin/codex"), &env)
}

#[test]
fn command_and_requests() {
    let s = codex_spec();
    assert_eq!(s.program, PathBuf::from("/nonexistent/bin/codex"));
    assert_eq!(s.args, vec![OsString::from("app-server")]);
    assert_eq!(s.work_dir, PathBuf::from("/nonexistent/work"));
    assert_eq!(s.timeout, TIMEOUT);
    let ProbeInput::Interactive { bytes, .. } = s.input else {
        panic!("stdin must stay open until reply 2");
    };
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.ends_with('\n'), "the last request needs its newline");
    let msgs: Vec<Value> = text.lines().map(value).collect();
    let methods: Vec<&str> = msgs.iter().map(|m| m["method"].as_str().unwrap()).collect();
    assert_eq!(methods, ["initialize", "initialized", "account/rateLimits/read"]);
    assert_eq!(msgs[0]["id"], 1);
    assert_eq!(msgs[2]["id"], 2);
}

#[test]
fn done_only_once_reply_2_arrives() {
    let ProbeInput::Interactive { done, .. } = codex_spec().input else {
        panic!("not interactive");
    };
    let without: String = REAL
        .lines()
        .filter(|l| value(l)["id"] != 2)
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(!done(b""));
    assert!(!done(without.as_bytes()));
    assert!(!done(&REAL.as_bytes()[..REAL.len() - 200]), "half a reply is not a reply");
    assert!(done(REAL.as_bytes()));
    assert!(done(API_KEY), "an error reply is also the reply");
}

// ---------------------------------------------------------------- threads in the last 24 hours

const NOW: i64 = 1_797_170_400;

fn threads(updated: &[i64], next: Value) -> Vec<u8> {
    let data: Vec<Value> = updated
        .iter()
        .map(|at| json!({"id": "t", "updatedAt": at, "preview": "\"id\":2 text"}))
        .collect();
    let reply = json!({"id": 2, "result": {"data": data, "nextCursor": next}});
    format!(
        "{{\"id\":1,\"result\":{{}}}}\n{{\"method\":\"thread/started\",\"params\":{{}}}}\n{reply}\n"
    )
    .into_bytes()
}

#[test]
fn threads_updated_in_the_last_day_are_counted() {
    use ai_quota::vendors::codex::parse_activity;
    let day = 24 * 60 * 60;
    let bytes = threads(&[NOW - 10, NOW - day, NOW - day - 1, NOW - 9 * day], json!("c"));
    assert_eq!(
        parse_activity(&bytes, NOW),
        Some(Activity {
            sessions: 2,
            more: false,
            requests: None,
        })
    );
    assert_eq!(parse_activity(&threads(&[], Value::Null), NOW).unwrap().sessions, 0);
}

#[test]
fn a_full_page_of_recent_threads_may_have_more() {
    use ai_quota::vendors::codex::parse_activity;
    let recent = vec![NOW - 5; 100];
    assert!(parse_activity(&threads(&recent, json!("next")), NOW).unwrap().more);
    assert!(!parse_activity(&threads(&recent, Value::Null), NOW).unwrap().more);
    assert!(!parse_activity(&threads(&recent[..99], json!("next")), NOW).unwrap().more);
}

#[test]
fn an_error_or_odd_thread_reply_is_no_activity() {
    use ai_quota::vendors::codex::parse_activity;
    let error = b"{\"id\":2,\"error\":{\"code\":-32601,\"message\":\"unknown method\"}}\n";
    assert_eq!(parse_activity(error, NOW), None);
    assert_eq!(parse_activity(b"{\"id\":2,\"result\":{}}\n", NOW), None);
    assert_eq!(parse_activity(b"", NOW), None);
    // A thread without a time is not counted, rather than failing the count.
    let odd = b"{\"id\":2,\"result\":{\"data\":[{\"updatedAt\":\"soon\"},{}]}}\n";
    assert_eq!(parse_activity(odd, NOW).unwrap().sessions, 0);
}

#[test]
fn the_thread_probe_asks_codex_for_its_index_only() {
    let env = ProbeEnv {
        home: PathBuf::from("/Users/u"),
        work_dir: PathBuf::from("/w"),
    };
    let spec = ai_quota::vendors::codex::activity_spec(&PathBuf::from("/bin/codex"), &env);
    assert_eq!(spec.args, [OsString::from("app-server")]);
    let ProbeInput::Interactive { bytes, done } = spec.input else {
        panic!("expected an interactive probe");
    };
    let request = String::from_utf8(bytes).unwrap();
    let list = request
        .lines()
        .map(value)
        .find(|v| v["method"] == "thread/list")
        .unwrap();
    assert_eq!(list["id"], 2);
    assert_eq!(list["params"]["useStateDbOnly"], true);
    assert_eq!(list["params"]["sourceKinds"], json!(["cli", "vscode", "exec"]));
    assert!(!request.contains("turn/start"));
    // Done only once the whole reply line has arrived.
    let reply = threads(&[NOW], Value::Null);
    assert!(done(&reply));
    assert!(!done(&reply[..reply.len() - 1]));
}
