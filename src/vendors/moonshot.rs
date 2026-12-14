use std::path::Path;

use serde_json::Value;

use crate::model::{CreditKind, Credits, Currency, ProbeError, Quota, Reset};
use crate::probe::{ProbeEnv, ProbeSpec};

use super::balance::{self, cents_from_value, failed};

pub const URL: &str = "https://api.moonshot.ai/v1/users/me/balance";

/// The reply is `{"code":0,"data":{"available_balance":0,...}}`. `status`
/// describes the request, not whether credits can be spent, so the reading is
/// marked available whenever the reply is well formed.
pub fn parse(bytes: &[u8]) -> Result<Quota, ProbeError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| failed("Moonshot output is not JSON".to_string()))?;

    if value.get("code").and_then(Value::as_f64) != Some(0.0) {
        return Err(failed("the Moonshot reply does not say code 0".to_string()));
    }
    let balance = value
        .get("data")
        .and_then(|data| data.get("available_balance"))
        .filter(|balance| balance.is_number())
        .ok_or_else(|| failed("the Moonshot reply has no available balance".to_string()))?;
    let cents = cents_from_value(balance)
        .ok_or_else(|| failed("the Moonshot balance is not a number".to_string()))?;

    Ok(Quota::Credits(Credits {
        remaining_cents: cents,
        limit_cents: None,
        currency: Currency::Usd,
        available: true,
        resets: Reset::Unknown,
        kind: CreditKind::ApiCredits,
    }))
}

pub fn spec(home: &Path, env: &ProbeEnv) -> Result<ProbeSpec, ProbeError> {
    balance::spec("Moonshot", "moonshotai", URL, home, env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_string() + name)
            .unwrap()
    }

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

    fn reply(balance: Value) -> Vec<u8> {
        serde_json::json!({"code": 0, "data": {"available_balance": balance}})
            .to_string()
            .into_bytes()
    }

    fn temp_home(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ai-quota-moonshot-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join(".pi/agent")).unwrap();
        dir
    }

    fn env(home: &Path) -> ProbeEnv {
        ProbeEnv {
            home: home.to_path_buf(),
            work_dir: home.join("work"),
        }
    }

    #[test]
    fn the_real_reply_is_an_empty_api_credit_balance() {
        assert_eq!(parse(&fixture("moonshot.json")), Ok(api_credits(0)));
    }

    #[test]
    fn cents_are_truncated_and_exponents_are_decimal() {
        for (balance, cents) in [
            (49.58894, 4958),
            (0.29, 29),
            (3.00001, 300),
            (0.00001, 0),
            (0.0, 0),
            (3.5, 350),
            (0.999, 99),
            (-0.12453, 0),
            (1234.56, 123456),
        ] {
            assert_eq!(
                parse(&reply(serde_json::json!(balance))),
                Ok(api_credits(cents))
            );
        }
        assert_eq!(
            parse(br#"{"code":0,"data":{"available_balance":1e-5}}"#),
            Ok(api_credits(0))
        );
        for value in [4.3e9, 1e18, 1e300] {
            assert_eq!(
                parse(&reply(serde_json::json!(value))),
                Ok(api_credits(u32::MAX)),
                "{value}"
            );
        }
    }

    #[test]
    fn the_code_must_be_the_number_zero() {
        for body in [
            br#"{"code":1,"data":{"available_balance":3.0}}"#.as_slice(),
            br#"{"code":"0","data":{"available_balance":3.0}}"#.as_slice(),
            br#"{"code":null,"data":{"available_balance":3.0}}"#.as_slice(),
            br#"{"data":{"available_balance":3.0}}"#.as_slice(),
        ] {
            assert!(matches!(parse(body), Err(ProbeError::Failed(_))));
        }
    }

    #[test]
    fn the_balance_must_be_a_json_number() {
        for body in [
            br#"{"code":0,"data":{"available_balance":"3.00"}}"#.as_slice(),
            br#"{"code":0,"data":{"available_balance":null}}"#.as_slice(),
            br#"{"code":0,"data":{}}"#.as_slice(),
            br#"{"code":0,"data":null}"#.as_slice(),
            br#"{"code":0}"#.as_slice(),
            b"" as &[u8],
            b"not json",
        ] {
            assert!(matches!(parse(body), Err(ProbeError::Failed(_))));
        }
    }

    #[test]
    fn the_key_travels_on_stdin_only() {
        let home = temp_home("key");
        std::fs::write(
            home.join(".pi/agent/auth.json"),
            r#"{"moonshotai":{"key":"sk-moonshot-secret"}}"#,
        )
        .unwrap();
        let probe = spec(&home, &env(&home)).unwrap();
        for arg in &probe.args {
            assert!(!arg.to_string_lossy().contains("sk-moonshot-secret"));
        }
        for (_, value) in &probe.env {
            assert!(!value.to_string_lossy().contains("sk-moonshot-secret"));
        }
        let crate::probe::ProbeInput::Bytes(bytes) = &probe.input else {
            panic!("curl config must be on stdin");
        };
        let config = String::from_utf8_lossy(bytes);
        assert!(config.contains(URL));
        assert!(config.contains("Authorization: Bearer sk-moonshot-secret"));
        assert!(config.contains("max-time = 10"));
        assert_eq!(probe.timeout, std::time::Duration::from_secs(12));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_missing_key_names_moonshot() {
        let home = temp_home("missing");
        let error = spec(&home, &env(&home)).err().expect("expected an error");
        assert_eq!(
            error,
            ProbeError::Failed("no Moonshot key in Pi's auth.json".into())
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
