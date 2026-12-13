use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{ProbeError, Quota};
use crate::probe::{ProbeEnv, ProbeInput, ProbeSpec, TIMEOUT};

pub const URL: &str = "https://api.deepseek.com/user/balance";
pub const COMMAND_KEY_NOTICE: &str = "Key is stored by a command, not supported";

fn failed(reason: &str) -> ProbeError {
    ProbeError::Failed(reason.to_string())
}

/// Reads a decimal money amount as whole cents. Digits past the second decimal
/// place are dropped rather than rounded, and a negative balance is zero.
fn cents_from_text(text: &str) -> Option<u32> {
    let text = text.trim();
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (unsigned, ""),
    };
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // "", "-" and "-." hold no digit, so they are not numbers at all.
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if negative {
        return Some(0);
    }
    let whole: u64 = whole.parse().ok()?;
    let mut digits = fraction.bytes();
    let d1 = digits.next().map_or(0, |b| (b - b'0') as u64);
    let d2 = digits.next().map_or(0, |b| (b - b'0') as u64);
    let cents = whole.saturating_mul(100).saturating_add(d1 * 10 + d2);
    Some(cents.min(u32::MAX as u64) as u32)
}

pub fn parse(bytes: &[u8]) -> Result<Quota, ProbeError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| failed("DeepSeek output is not JSON"))?;

    let available = value
        .get("is_available")
        .and_then(Value::as_bool)
        .ok_or_else(|| failed("the DeepSeek reply has no availability flag"))?;

    let infos = value
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or_else(|| failed("the DeepSeek reply has no balances"))?;
    let usd = infos
        .iter()
        .find(|info| info.get("currency").and_then(Value::as_str) == Some("USD"))
        .ok_or_else(|| failed("the DeepSeek reply has no USD balance"))?;

    let text = match usd.get("total_balance") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => return Err(failed("the DeepSeek reply has no USD total")),
    };
    let cents = cents_from_text(&text).ok_or_else(|| failed("the USD total is not a number"))?;

    Ok(Quota::Balance { cents, available })
}

/// A key is pasted into a curl config file, so anything that could end the line
/// or the quoted string would let the key inject config. Such a key is refused.
fn check_key(key: &str) -> Result<(), ProbeError> {
    if key.is_empty() {
        return Err(failed("the DeepSeek key is empty"));
    }
    if key.starts_with('!') {
        return Err(ProbeError::Notice(COMMAND_KEY_NOTICE.to_string()));
    }
    if key
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control() || c == '\u{7f}')
    {
        return Err(failed(
            "the DeepSeek key has characters that cannot be used",
        ));
    }
    Ok(())
}

fn read_key(home: &Path) -> Result<String, ProbeError> {
    let path = home.join(".pi/agent/auth.json");
    let bytes = std::fs::read(&path).map_err(|_| failed("no DeepSeek key in Pi's auth.json"))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| failed("Pi's auth.json is not readable"))?;
    let key = value
        .get("deepseek")
        .and_then(|entry| entry.get("key"))
        .and_then(Value::as_str)
        .ok_or_else(|| failed("no DeepSeek key in Pi's auth.json"))?;
    check_key(key)?;
    Ok(key.to_string())
}

pub fn spec(home: &Path, env: &ProbeEnv) -> Result<ProbeSpec, ProbeError> {
    let key = read_key(home)?;
    // The key travels on stdin so it never appears in the process list.
    // -q first: curl also reads ~/.curlrc before its arguments, and a proxy or
    // url setting there would receive the key. -q is only honoured first.
    let config = format!(
        "silent\nshow-error\nfail\nmax-time = 15\nproto = \"=https\"\nmax-redirs = 0\nurl = \"{URL}\"\nheader = \"Authorization: Bearer {key}\"\n"
    );
    Ok(ProbeSpec {
        program: PathBuf::from("/usr/bin/curl"),
        args: vec![
            OsString::from("-q"),
            OsString::from("-K"),
            OsString::from("-"),
        ],
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Bytes(config.into_bytes()),
        timeout: TIMEOUT,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_string() + name)
            .unwrap()
    }

    fn temp_home(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ai-quota-deepseek-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join(".pi/agent")).unwrap();
        dir
    }

    fn write_auth(home: &Path, key: &str) {
        let body = format!(
            r#"{{"deepseek":{{"key":{}}}}}"#,
            serde_json::to_string(key).unwrap()
        );
        std::fs::write(home.join(".pi/agent/auth.json"), body).unwrap();
    }

    fn env(home: &Path) -> ProbeEnv {
        ProbeEnv {
            home: home.to_path_buf(),
            work_dir: home.join("work"),
        }
    }

    #[test]
    fn real_output_is_read() {
        assert_eq!(
            parse(&fixture("deepseek.json")).unwrap(),
            Quota::Balance {
                cents: 301,
                available: true
            }
        );
        assert_eq!(
            parse(&fixture("deepseek-low.json")).unwrap(),
            Quota::Balance {
                cents: 42,
                available: false
            }
        );
    }

    #[test]
    fn a_non_usd_balance_is_a_failed_read() {
        assert!(matches!(
            parse(&fixture("deepseek-cny-only.json")),
            Err(ProbeError::Failed(_))
        ));
        assert!(matches!(parse(b"not json"), Err(ProbeError::Failed(_))));
        assert!(matches!(
            parse(br#"{"is_available":true,"balance_infos":[]}"#),
            Err(ProbeError::Failed(_))
        ));
    }

    #[test]
    fn cents_are_truncated_not_rounded() {
        assert_eq!(cents_from_text("3.01"), Some(301));
        assert_eq!(cents_from_text("0"), Some(0));
        assert_eq!(cents_from_text("0.4"), Some(40));
        assert_eq!(cents_from_text("0.099"), Some(9));
        assert_eq!(cents_from_text("3.0199"), Some(301));
        assert_eq!(cents_from_text("12"), Some(1200));
        assert_eq!(cents_from_text("-2.50"), Some(0));
        assert_eq!(cents_from_text("-0.01"), Some(0));
        assert_eq!(cents_from_text(" 3.01 "), Some(301));
        assert_eq!(cents_from_text("abc"), None);
        assert_eq!(cents_from_text("3.0x"), None);
        assert_eq!(cents_from_text("3."), Some(300));
    }

    #[test]
    fn text_without_a_digit_is_not_a_number() {
        assert_eq!(cents_from_text(""), None);
        assert_eq!(cents_from_text("-"), None);
        assert_eq!(cents_from_text("-."), None);
        assert_eq!(cents_from_text("."), None);
        // A negative amount with a digit is a real (spent through) balance.
        assert_eq!(cents_from_text("-.5"), Some(0));
        assert_eq!(cents_from_text("-3"), Some(0));
    }

    #[test]
    fn a_command_key_is_not_run() {
        let home = temp_home("command");
        write_auth(&home, "!security find-generic-password");
        let error = match spec(&home, &env(&home)) {
            Ok(_) => panic!("a command key must not be run"),
            Err(error) => error,
        };
        assert_eq!(error, ProbeError::Notice(COMMAND_KEY_NOTICE.to_string()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_key_that_could_escape_the_config_is_refused() {
        let home = temp_home("inject");
        for key in [
            "sk-\"bad",
            "sk-bad\\",
            "sk-bad\nurl = \"http://evil\"",
            "sk-bad\r",
            "sk-bad\u{1}",
        ] {
            write_auth(&home, key);
            assert!(
                matches!(spec(&home, &env(&home)), Err(ProbeError::Failed(_))),
                "{key:?} was accepted"
            );
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_key_goes_on_stdin_and_nowhere_else() {
        let home = temp_home("key");
        write_auth(&home, "sk-test-123");
        let probe = spec(&home, &env(&home)).unwrap();
        assert_eq!(probe.program, PathBuf::from("/usr/bin/curl"));
        assert_eq!(
            probe.args,
            vec![
                OsString::from("-q"),
                OsString::from("-K"),
                OsString::from("-")
            ]
        );
        for (_, value) in &probe.env {
            assert!(!value.to_string_lossy().contains("sk-test-123"));
        }
        for arg in &probe.args {
            assert!(!arg.to_string_lossy().contains("sk-test-123"));
        }
        let config = match &probe.input {
            ProbeInput::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            _ => panic!("curl config must be written to stdin"),
        };
        assert!(config.contains("sk-test-123"), "the key reaches curl");
        assert!(config.contains(URL));
        assert!(config.contains("fail"), "HTTP errors must fail");
        assert!(config.contains("max-time"), "curl needs a timeout");
        assert!(
            config.contains("proto = \"=https\""),
            "the transfer must be https"
        );
        assert!(
            config.contains("max-redirs = 0"),
            "no redirect may carry the key"
        );
        assert!(config.contains("header = \"Authorization: Bearer sk-test-123\""));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_missing_key_or_auth_file_is_a_failed_read() {
        let home = temp_home("missing");
        assert!(matches!(
            spec(&home, &env(&home)),
            Err(ProbeError::Failed(_))
        ));
        std::fs::write(
            home.join(".pi/agent/auth.json"),
            br#"{"codex":{"key":"x"}}"#,
        )
        .unwrap();
        assert!(matches!(
            spec(&home, &env(&home)),
            Err(ProbeError::Failed(_))
        ));
        let _ = std::fs::remove_dir_all(&home);
    }
}
