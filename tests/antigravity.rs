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
