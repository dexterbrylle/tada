use std::path::Path;

use serde_json::Value;

use crate::model::{Credits, ProbeError, Quota};
use crate::probe::{ProbeEnv, ProbeSpec};

use super::balance::{self, cents_from_value, failed};

pub const URL: &str = "https://api.deepseek.com/user/balance";
pub const COMMAND_KEY_NOTICE: &str = balance::COMMAND_KEY_NOTICE;

pub fn parse(bytes: &[u8]) -> Result<Quota, ProbeError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| failed("DeepSeek output is not JSON".to_string()))?;

    let available = value
        .get("is_available")
        .and_then(Value::as_bool)
        .ok_or_else(|| failed("the DeepSeek reply has no availability flag".to_string()))?;

    let infos = value
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or_else(|| failed("the DeepSeek reply has no balances".to_string()))?;
    let usd = infos
        .iter()
        .find(|info| info.get("currency").and_then(Value::as_str) == Some("USD"))
        .ok_or_else(|| failed("the DeepSeek reply has no USD balance".to_string()))?;

    let cents = usd
        .get("total_balance")
        .and_then(cents_from_value)
        .ok_or_else(|| failed("the USD total is not a number".to_string()))?;

    Ok(Quota::Credits(Credits::prepaid_usd(cents, available)))
}

pub fn spec(home: &Path, env: &ProbeEnv) -> Result<ProbeSpec, ProbeError> {
    balance::spec("DeepSeek", "deepseek", URL, home, env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendors::balance::cents_from_text as cents;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_string() + name)
            .unwrap()
    }

    fn temp_home(tag: &str) -> std::path::PathBuf {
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
            Quota::Credits(Credits::prepaid_usd(301, true))
        );
        assert_eq!(
            parse(&fixture("deepseek-low.json")).unwrap(),
            Quota::Credits(Credits::prepaid_usd(42, false))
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
    fn a_number_or_a_string_balance_both_read() {
        let number = br#"{"is_available":true,"balance_infos":[
            {"currency":"USD","total_balance":3.01}]}"#;
        assert_eq!(
            parse(number).unwrap(),
            Quota::Credits(Credits::prepaid_usd(301, true))
        );
        let exponent = br#"{"is_available":true,"balance_infos":[
            {"currency":"USD","total_balance":1e-5}]}"#;
        assert_eq!(
            parse(exponent).unwrap(),
            Quota::Credits(Credits::prepaid_usd(0, true))
        );
    }

    #[test]
    fn cents_are_truncated_not_rounded() {
        assert_eq!(cents("3.01"), Some(301));
        assert_eq!(cents("0"), Some(0));
        assert_eq!(cents("0.4"), Some(40));
        assert_eq!(cents("0.099"), Some(9));
        assert_eq!(cents("3.0199"), Some(301));
        assert_eq!(cents("12"), Some(1200));
        assert_eq!(cents("-2.50"), Some(0));
        assert_eq!(cents(" 3.01 "), Some(301));
        assert_eq!(cents("abc"), None);
        assert_eq!(cents("3.0x"), None);
        assert_eq!(cents("3."), Some(300));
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
        assert_eq!(probe.program, std::path::PathBuf::from("/usr/bin/curl"));
        for (_, value) in &probe.env {
            assert!(!value.to_string_lossy().contains("sk-test-123"));
        }
        for arg in &probe.args {
            assert!(!arg.to_string_lossy().contains("sk-test-123"));
        }
        let crate::probe::ProbeInput::Bytes(bytes) = &probe.input else {
            panic!("curl config must be written to stdin");
        };
        let config = String::from_utf8_lossy(bytes).into_owned();
        assert!(config.contains("sk-test-123"), "the key reaches curl");
        assert!(config.contains(URL));
        assert!(config.contains("fail"), "HTTP errors must fail");
        assert!(config.contains("max-time = 10"), "curl needs a timeout");
        assert!(config.contains("proto = \"=https\""));
        assert!(config.contains("max-redirs = 0"));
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
