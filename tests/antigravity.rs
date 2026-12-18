mod common;

use std::ffi::OsString;
use std::path::PathBuf;

use ai_quota::model::*;
use ai_quota::probe::{ProbeEnv, TIMEOUT};
use ai_quota::vendors::antigravity::{parse, spec};
use common::*;
use serde_json::{json, Value};

const REAL: &[u8] = include_bytes!("fixtures/antigravity.json");
const DISABLED: &[u8] = include_bytes!("fixtures/antigravity-disabled.json");

fn split(q: Result<Quota, ProbeError>) -> Vec<Pool> {
    match q {
        Ok(Quota::Pools {
            pools,
            reset_credit: None,
            extra_credits: None,
        }) => pools,
        other => panic!("expected pools, got {other:?}"),
    }
}

fn reset(d: i64, h: i64, m: i64, s: i64) -> Reset {
    Reset::At(utc(2026, 12, d, h, m, s))
}

fn named(name: &str, windows: Vec<Window>) -> Pool {
    Pool { name: Some(name.into()), windows }
}

#[test]
fn real_output() {
    assert_eq!(
        split(parse(REAL)),
        vec![
            named(
                "Gemini",
                vec![
                    window(Label::FiveHour, 80, reset(13, 18, 7, 17), true),
                    window(Label::Week, 90, reset(20, 4, 13, 57), true),
                ]
            ),
            named(
                "Claude and GPT",
                vec![window(Label::Week, 0, reset(19, 17, 48, 15), true)]
            ),
        ]
    );
}

#[test]
fn disabled_windows_and_empty_pools_are_dropped() {
    // "MODELS" in capitals, a tiny fraction, and a pool with only disabled buckets.
    assert_eq!(
        split(parse(DISABLED)),
        vec![named("Gemini", vec![window(Label::Week, 1, reset(20, 4, 13, 57), true)])]
    );
}

#[test]
fn name_without_the_suffix_is_kept() {
    let mut d: Value = serde_json::from_slice(REAL).unwrap();
    d["command"]["data"]["groups"][0]["name"] = json!("Other");
    let pools = split(parse(&serde_json::to_vec(&d).unwrap()));
    assert_eq!(pools[0].name.as_deref(), Some("Other"));
}

#[test]
fn bad_output_fails() {
    assert_failed(parse(b""));
    assert_failed(parse(b"not json"));
    assert_failed(parse(b"{}"));
    assert_failed(parse(&REAL[..REAL.len() / 2]));
}

#[test]
fn command() {
    let env = ProbeEnv {
        home: PathBuf::from("/nonexistent/home"),
        work_dir: PathBuf::from("/nonexistent/work"),
    };
    let s = spec(&PathBuf::from("/nonexistent/bin/agy"), &env);
    assert_eq!(s.program, PathBuf::from("/nonexistent/bin/agy"));
    assert_eq!(s.args, vec![OsString::from("usage"), OsString::from("--json")]);
    assert_eq!(s.work_dir, env.work_dir);
    assert_eq!(s.timeout, TIMEOUT);
}

// ---------------------------------------------------------------- conversations in the last 24 hours

const NOW: i64 = 1_797_170_400;

/// The `agy conversations list` table, oldest first, with made-up titles.
fn table(ages: &[i64]) -> Vec<u8> {
    let mut text = format!(
        "Saved conversations: {} (total 9.9 MB)\n\nID                                    SIZE      MODIFIED          STATUS  TITLE\n",
        ages.len()
    );
    for (index, age) in ages.iter().enumerate() {
        let at = ai_quota::timefmt::local_minute(NOW - age);
        text.push_str(&format!(
            "0000000{index}-1111-2222-3333-444444444444  1.3 MB    {at}  idle    Plan 2026-12-31 23:59 launch\n"
        ));
    }
    text.into_bytes()
}

#[test]
fn conversations_modified_in_the_last_day_are_counted() {
    use ai_quota::vendors::antigravity::parse_activity;
    let day = 24 * 60 * 60;
    let bytes = table(&[30 * day, day + 120, day - 60, 3600, 0]);
    assert_eq!(
        parse_activity(&bytes, NOW),
        Some(Activity {
            sessions: 3,
            more: false,
            requests: None,
        })
    );
    assert_eq!(parse_activity(&table(&[]), NOW).unwrap().sessions, 0);
}

#[test]
fn only_the_time_column_counts_never_the_title() {
    use ai_quota::vendors::antigravity::parse_activity;
    // A title with a recent-looking date in it does not make an old row recent.
    let text = "Saved conversations: 1 (total 1 KB)\n\
                00000000-1111-2222-3333-444444444444  1.0 KB    2020-01-01 00:00  idle    2099-01-01 00:00\n";
    assert_eq!(parse_activity(text.as_bytes(), NOW).unwrap().sessions, 0);
    // A row whose columns moved is skipped.
    let moved = "Saved conversations: 1 (total 1 KB)\n\
                 00000000-1111-2222-3333-444444444444  2099-01-01 00:00  1.0 KB  idle  Title\n";
    assert_eq!(parse_activity(moved.as_bytes(), NOW).unwrap().sessions, 0);
}

#[test]
fn other_output_is_no_activity() {
    use ai_quota::vendors::antigravity::parse_activity;
    assert_eq!(parse_activity(REAL, NOW), None);
    assert_eq!(parse_activity(b"", NOW), None);
    assert_eq!(parse_activity(&[0xff, 0xfe], NOW), None);
}

#[test]
fn the_conversation_probe_lists_every_conversation() {
    let env = ProbeEnv {
        home: PathBuf::from("/Users/u"),
        work_dir: PathBuf::from("/w"),
    };
    let spec = ai_quota::vendors::antigravity::activity_spec(&PathBuf::from("/bin/agy"), &env);
    let args: Vec<&str> = spec.args.iter().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(args, ["conversations", "list", "--limit", "0", "--sort", "age"]);
}
