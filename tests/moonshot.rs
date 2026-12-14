//! The Moonshot balance call, its parser, the shared balance-call limits and
//! Moonshot's detection from Pi's auth file.
mod common;

use std::path::PathBuf;
use std::time::Duration;

use ai_quota::detect::{detect, Installed};
use ai_quota::model::*;
use ai_quota::probe::{ProbeEnv, ProbeInput, ProbeSpec};
use ai_quota::vendors::deepseek;
use ai_quota::vendors::moonshot::{parse, spec, URL};
use common::*;
use serde_json::json;

const REAL: &[u8] = include_bytes!("fixtures/moonshot.json");
const KEY: &str = "sk-test-0123456789abcdef";
const AUTH: &str = ".pi/agent/auth.json";

fn api_credits(cents: u32) -> Quota {
    Quota::Credits(Credits {
        remaining_cents: cents,
        limit_cents: None,
        currency: Currency::Usd,
        available: true,
        resets: Reset::Unknown,
        kind: CreditKind::ApiCredits,
    })
}

fn reply(balance: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"code": 0, "data": {"available_balance": balance}})).unwrap()
}

fn balance_of(value: f64) -> Result<Quota, ProbeError> {
    parse(&reply(json!(value)))
}

#[test]
fn the_real_reply_is_an_empty_api_credit_balance() {
    assert_eq!(parse(REAL), Ok(api_credits(0)));
}

#[test]
fn cents_are_truncated_never_rounded() {
    for (value, cents) in [
        (49.58894, 4958),
        (0.29, 29),
        (3.00001, 300),
        (0.00001, 0),
        (0.0, 0),
        (3.0, 300),
        (3.5, 350),
        (0.999, 99),
        (-0.12453, 0),
        (-3.0, 0),
        (1234.56, 123456),
    ] {
        assert_eq!(balance_of(value), Ok(api_credits(cents)), "{value}");
    }
}

#[test]
fn a_huge_balance_saturates() {
    for value in [4.3e9, 1e18, 1e300] {
        assert_eq!(balance_of(value), Ok(api_credits(u32::MAX)), "{value}");
    }
}

#[test]
fn the_code_must_be_the_number_zero() {
    for code in [json!(1), json!(-1), json!("0"), json!(null), json!(true)] {
        let body = serde_json::to_vec(&json!({"code": code, "data": {"available_balance": 3.0}}))
            .unwrap();
        assert_failed(parse(&body));
    }
    let body = serde_json::to_vec(&json!({"data": {"available_balance": 3.0}})).unwrap();
    assert_failed(parse(&body));
}

#[test]
fn the_balance_must_be_a_json_number() {
    for balance in [
        json!("3.00"),
        json!(null),
        json!(true),
        json!([3.0]),
        json!({"amount": 3.0}),
    ] {
        assert_failed(parse(&reply(balance)));
    }
    let body = serde_json::to_vec(&json!({"code": 0, "data": {}})).unwrap();
    assert_failed(parse(&body));
    let body = serde_json::to_vec(&json!({"code": 0, "data": null})).unwrap();
    assert_failed(parse(&body));
    let body = serde_json::to_vec(&json!({"code": 0})).unwrap();
    assert_failed(parse(&body));
}

#[test]
fn a_malformed_reply_fails() {
    for body in [
        &b""[..],
        b"not json",
        b"{}",
        br#"{"code":0,"data":[0]}"#,
        br#"{"code":0,"data":{"available_balance":}}"#,
    ] {
        assert_failed(parse(body));
    }
}

fn env_of(h: &TempHome) -> ProbeEnv {
    ProbeEnv {
        home: h.path().to_path_buf(),
        work_dir: h.path().join("work"),
    }
}

fn home_with(auth: &str) -> (TempHome, ProbeEnv) {
    let h = TempHome::new("moonshot");
    h.file(AUTH, auth);
    let env = env_of(&h);
    (h, env)
}

fn home_with_key(key: &str) -> (TempHome, ProbeEnv) {
    home_with(
        &json!({"other": {"key": "other-secret"}, "moonshotai": {"type": "api_key", "key": key}})
            .to_string(),
    )
}

fn build(env: &ProbeEnv) -> Result<ProbeSpec, ProbeError> {
    spec(&env.home, env)
}

fn built(env: &ProbeEnv) -> ProbeSpec {
    build(env).unwrap_or_else(|e| panic!("no spec: {e:?}"))
}

/// Args, environment and stdin config.
fn parts(s: &ProbeSpec) -> (Vec<String>, Vec<String>, String) {
    let args = s.args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let env = s
        .env
        .iter()
        .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
        .collect();
    let ProbeInput::Bytes(b) = &s.input else {
        panic!("curl's config goes on stdin, then stdin closes");
    };
    (args, env, String::from_utf8(b.clone()).unwrap())
}

/// The value of a `name = value` line of a curl config, quotes removed.
fn setting(config: &str, name: &str) -> Option<String> {
    config.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == name).then(|| value.trim().trim_matches('"').to_string())
    })
}

fn has_line(config: &str, name: &str) -> bool {
    config.lines().any(|line| {
        line.trim()
            .split([' ', '=', ':'])
            .next()
            .is_some_and(|key| key == name)
    })
}

#[test]
fn curl_gets_the_key_on_stdin_only() {
    let (_h, env) = home_with_key(KEY);
    let s = built(&env);
    assert_eq!(s.program, PathBuf::from("/usr/bin/curl"));
    assert_eq!(s.work_dir, env.work_dir);
    let (args, vars, config) = parts(&s);
    assert!(args.windows(2).any(|w| w == ["-K", "-"]), "{args:?}");
    assert!(args.iter().any(|a| a == "-q"), "curl must ignore ~/.curlrc: {args:?}");
    for a in args.iter().chain(&vars) {
        assert!(!a.contains(KEY), "the key leaked outside stdin");
        assert!(!a.contains("other-secret"));
    }
    assert!(config.contains("Authorization"), "no authorization header in the config");
    assert!(config.contains(&format!("Bearer {KEY}")), "no bearer header in the config");
    assert!(!config.contains("other-secret"));
    assert!(config.contains(URL), "the Moonshot balance URL is missing");
}

#[test]
fn curl_is_https_only_and_never_follows_a_redirect() {
    let (_h, env) = home_with_key(KEY);
    let (_, _, config) = parts(&built(&env));
    assert_eq!(setting(&config, "proto").as_deref(), Some("=https"));
    assert_eq!(setting(&config, "max-redirs").as_deref(), Some("0"));
    for line in ["silent", "show-error", "fail"] {
        assert!(has_line(&config, line), "the config has no {line}: {config}");
    }
}

#[test]
fn both_balance_calls_stop_at_ten_seconds_and_are_killed_at_twelve() {
    let (_h, env) = home_with_key(KEY);
    let moonshot = built(&env);
    assert_eq!(moonshot.timeout, Duration::from_secs(12));

    let h = TempHome::new("deepseek-limits");
    h.file(
        AUTH,
        json!({"deepseek": {"key": "sk-deepseek-secret"}}).to_string(),
    );
    let env = env_of(&h);
    let deepseek = deepseek::spec(&env.home, &env).unwrap_or_else(|e| panic!("no spec: {e:?}"));
    assert_eq!(deepseek.timeout, Duration::from_secs(12));

    for (name, s) in [("moonshot", &moonshot), ("deepseek", &deepseek)] {
        let (_, _, config) = parts(s);
        assert_eq!(
            setting(&config, "max-time").as_deref(),
            Some("10"),
            "{name} max-time: {config}"
        );
        assert_eq!(setting(&config, "proto").as_deref(), Some("=https"), "{name}");
        assert_eq!(setting(&config, "max-redirs").as_deref(), Some("0"), "{name}");
        assert!(!config.to_lowercase().contains("http://"), "{name} allows plain http");
    }
    assert!(parts(&deepseek).2.contains(deepseek::URL));
}

#[test]
fn command_keys_are_never_run() {
    let h = TempHome::new("moonshot-cmd");
    let marker = h.path().join("ran");
    h.file(
        AUTH,
        json!({"moonshotai": {"key": format!("!/usr/bin/touch {}", marker.display())}}).to_string(),
    );
    let e = build(&env_of(&h)).err().expect("the command key must not run");
    assert_eq!(
        e,
        ProbeError::Notice("Key is stored by a command, not supported".into())
    );
    assert!(!format!("{e:?}").contains("ran"), "the key is in the error");
    assert!(!marker.exists(), "the command was run");
}

#[test]
fn keys_that_could_inject_config_fail() {
    for bad in [
        "",
        "sk-SECRET\"x",
        "sk-SECRET\\x",
        "sk-SECRET\nurl = http://example.invalid",
        "sk-SECRET\rx",
        "sk-SECRET\tx",
        "sk-SECRET\u{0}x",
        "sk-SECRET\u{7f}x",
    ] {
        let (_h, env) = home_with_key(bad);
        let e = build(&env).err().unwrap_or_else(|| panic!("accepted {bad:?}"));
        assert!(matches!(e, ProbeError::Failed(_)), "{e:?}");
        assert!(!format!("{e:?}").contains("SECRET"), "the key is in the error");
    }
}

#[test]
fn missing_or_broken_auth_is_an_error() {
    for auth in [
        "not json sk-SECRET",
        "{}",
        "{\"moonshotai\":{}}",
        "{\"moonshotai\":{\"key\":null}}",
        "{\"deepseek\":{\"key\":\"sk-other\"}}",
        "{\"other\":{\"key\":\"sk-SECRET\"}}",
    ] {
        let (_h, env) = home_with(auth);
        let e = build(&env).err().unwrap_or_else(|| panic!("accepted {auth}"));
        assert!(!format!("{e:?}").contains("SECRET"), "{e:?}");
    }
    let h = TempHome::new("moonshot-none");
    assert!(build(&env_of(&h)).is_err());
}

fn look(h: &TempHome) -> Vec<Installed> {
    detect(h.path(), &[], &|_: &str| None)
}

#[test]
fn moonshot_comes_from_pis_auth_file() {
    let h = TempHome::new("moonshot-detect");
    h.file(AUTH, r#"{"moonshotai":{"key":"sk-test"}}"#);
    assert_eq!(
        look(&h),
        vec![Installed {
            vendor: Vendor::Moonshot,
            program: None,
        }]
    );
}

#[test]
fn deepseek_and_moonshot_are_both_found_in_vendor_order() {
    let h = TempHome::new("both");
    h.file(
        AUTH,
        r#"{"moonshotai":{"key":"sk-a"},"deepseek":{"key":"sk-b"}}"#,
    );
    assert_eq!(
        look(&h),
        vec![
            Installed {
                vendor: Vendor::DeepSeek,
                program: None,
            },
            Installed {
                vendor: Vendor::Moonshot,
                program: None,
            },
        ]
    );
}

#[test]
fn other_auth_entries_never_stand_in_for_moonshot() {
    for auth in [
        r#"{"openai-codex":{"key":"sk-test"}}"#,
        r#"{"openai-codex":{"access":"x"},"openai":{}}"#,
        r#"{"moonshot":{"key":"sk-test"}}"#,
        r#"{"moonshotai":"sk-test"}"#,
        r#"{"moonshotai":[]}"#,
        "not json",
    ] {
        let h = TempHome::new("moonshot-other");
        h.file(AUTH, auth);
        assert_eq!(look(&h), vec![], "{auth}");
    }
}
