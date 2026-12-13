mod common;

use std::path::PathBuf;

use ai_quota::model::*;
use ai_quota::probe::{ProbeEnv, ProbeInput, ProbeSpec};
use ai_quota::vendors::deepseek::{parse, spec};
use common::*;
use serde_json::json;

const REAL: &[u8] = include_bytes!("fixtures/deepseek.json");
const LOW: &[u8] = include_bytes!("fixtures/deepseek-low.json");
const CNY: &[u8] = include_bytes!("fixtures/deepseek-cny-only.json");

const KEY: &str = "sk-test-0123456789abcdef";
const AUTH: &str = ".pi/agent/auth.json";

fn with_total(total: &str) -> Result<Quota, ProbeError> {
    let d = json!({"is_available": true, "balance_infos": [
        {"currency": "CNY", "total_balance": "99.00"},
        {"currency": "USD", "total_balance": total},
    ]});
    parse(&serde_json::to_vec(&d).unwrap())
}

#[test]
fn real_output() {
    assert_eq!(parse(REAL), Ok(balance(301, true)));
    assert_eq!(parse(LOW), Ok(balance(42, false)));
}

#[test]
fn cents_from_text_round_down() {
    for (text, cents) in [
        ("0.29", 29),
        ("1.15", 115),
        ("3", 300),
        ("3.5", 350),
        ("3.019", 301),
        ("0.999", 99),
        ("0.00", 0),
        ("-1.50", 0),
        ("1234.56", 123456),
    ] {
        assert_eq!(with_total(text), Ok(balance(cents, true)), "{text}");
    }
}

#[test]
fn bad_output_fails() {
    assert_failed(parse(CNY));
    assert_failed(parse(b""));
    assert_failed(parse(b"not json"));
    assert_failed(parse(b"{\"is_available\":true,\"balance_infos\":[]}"));
    assert_failed(with_total("abc"));
}

fn env_of(h: &TempHome) -> ProbeEnv {
    ProbeEnv {
        home: h.path().to_path_buf(),
        work_dir: h.path().join("work"),
    }
}

fn home_with(auth: &str) -> (TempHome, ProbeEnv) {
    let h = TempHome::new("deepseek");
    h.file(AUTH, auth);
    let env = env_of(&h);
    (h, env)
}

fn home_with_key(key: &str) -> (TempHome, ProbeEnv) {
    home_with(
        &json!({"other": {"key": "other-secret"}, "deepseek": {"type": "api_key", "key": key}})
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

#[test]
fn curl_gets_the_key_on_stdin_only() {
    let (_h, env) = home_with_key(KEY);
    let s = built(&env);
    assert_eq!(s.program, PathBuf::from("/usr/bin/curl"));
    assert_eq!(s.work_dir, env.work_dir);
    let (args, vars, config) = parts(&s);
    assert!(args.windows(2).any(|w| w == ["-K", "-"]), "{args:?}");
    for a in args.iter().chain(&vars) {
        assert!(!a.contains(KEY), "the key leaked outside stdin");
        assert!(!a.contains("other-secret"));
    }
    assert!(config.contains("Authorization"), "no authorization header in the config");
    assert!(config.contains(&format!("Bearer {KEY}")), "no bearer header in the config");
    assert!(!config.contains("other-secret"));
    let everything = format!("{}\n{config}", args.join("\n"));
    assert!(everything.contains("https://api.deepseek.com/user/balance"));
}

#[test]
fn curl_fails_on_http_errors_and_times_out() {
    let (_h, env) = home_with_key(KEY);
    let (args, _, config) = parts(&built(&env));
    // Either on the command line or in the config.
    let short = |a: &str, c: char| a.starts_with('-') && !a.starts_with("--") && a.contains(c);
    let config_key = |names: &[&str]| {
        config.lines().any(|l| {
            let l = l.trim_start().trim_start_matches('-');
            let key = l.split([' ', '=', ':']).next().unwrap_or("");
            names.contains(&key)
        })
    };
    assert!(
        args.iter().any(|a| a.starts_with("--fail") || short(a, 'f'))
            || config_key(&["fail", "fail-with-body", "f"]),
        "curl must fail on HTTP errors"
    );
    assert!(
        args.iter().any(|a| a.starts_with("--max-time") || short(a, 'm'))
            || config_key(&["max-time", "m"]),
        "curl must have a time limit"
    );
}

#[test]
fn command_keys_are_never_run() {
    let h = TempHome::new("deepseek-cmd");
    let marker = h.path().join("ran");
    h.file(
        AUTH,
        json!({"deepseek": {"key": format!("!/usr/bin/touch {}", marker.display())}}).to_string(),
    );
    assert_eq!(
        build(&env_of(&h)).err(),
        Some(ProbeError::Notice("Key is stored by a command, not supported".into()))
    );
    assert!(!marker.exists(), "the command was run");
}

#[test]
fn keys_that_could_inject_config_fail() {
    for bad in [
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
        "{\"deepseek\":{}}",
        "{\"other\":{\"key\":\"sk-SECRET\"}}",
    ] {
        let (_h, env) = home_with(auth);
        let e = build(&env).err().unwrap_or_else(|| panic!("accepted {auth}"));
        assert!(!format!("{e:?}").contains("SECRET"), "{e:?}");
    }
    let h = TempHome::new("deepseek-none");
    assert!(build(&env_of(&h)).is_err());
}
