use std::ffi::OsString;
use std::path::Path;

use serde_json::Value;

use crate::model::{Label, Pool, ProbeError, Quota, Reset, ResetCredit, Window};
use crate::probe::{ProbeEnv, ProbeInput, ProbeSpec, TIMEOUT};

// The API-key output shape for Quota::NoPlanLimits is unverified: it is
// expected to be a JSON-RPC error on id 2 asking for ChatGPT authentication.
const REQUESTS: &str = concat!(
    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"ai-quota","version":"0.1.0"}}}"#,
    "\n",
    r#"{"method":"initialized"}"#,
    "\n",
    r#"{"id":2,"method":"account/rateLimits/read"}"#,
    "\n",
);

fn failed(reason: &str) -> ProbeError {
    ProbeError::Failed(reason.to_string())
}

/// True once a JSON line carrying `"id": 2` is complete in the captured output.
fn reply_seen(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes).lines().any(|line| {
        serde_json::from_str::<Value>(line.trim())
            .ok()
            .and_then(|value| value.get("id").and_then(Value::as_i64))
            == Some(2)
    })
}

pub fn parse(bytes: &[u8]) -> Result<Quota, ProbeError> {
    let text = String::from_utf8_lossy(bytes);
    let reply = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find(|value| value.get("id").and_then(Value::as_i64) == Some(2))
        .ok_or_else(|| failed("Codex did not answer the limits request"))?;

    if let Some(error) = reply.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase();
        if message.contains("chatgpt authentication required") {
            return Ok(Quota::NoPlanLimits);
        }
        return Err(failed("Codex returned an error"));
    }

    let result = reply
        .get("result")
        .ok_or_else(|| failed("the Codex reply has no result"))?;
    let limits = result
        .get("rateLimits")
        .and_then(Value::as_object)
        .ok_or_else(|| failed("the Codex reply has no rate limits"))?;

    let mut five_hour: Option<Window> = None;
    let mut week: Option<Window> = None;
    for window in limits.values() {
        let Some(duration) = window.get("windowDurationMins").and_then(Value::as_i64) else {
            continue;
        };
        // Windows are identified by their length, never by primary or secondary.
        let label = match duration {
            300 => Label::FiveHour,
            10080 => Label::Week,
            _ => continue,
        };
        // A recognised window that cannot be read is a failed read, not a
        // window to leave out: leaving it out would show a better value.
        let used = window
            .get("usedPercent")
            .and_then(Value::as_f64)
            .ok_or_else(|| failed("a Codex window has no used percent"))?;
        let left_pct = crate::model::left_from_used(used)
            .ok_or_else(|| failed("a Codex window has an unreadable used percent"))?;
        let resets = match window.get("resetsAt").and_then(Value::as_i64) {
            Some(at) => Reset::At(at),
            None => Reset::Unknown,
        };
        match label {
            Label::FiveHour if five_hour.is_none() => {
                five_hour = Some(Window {
                    label,
                    left_pct,
                    resets,
                    in_icon: true,
                });
            }
            Label::Week if week.is_none() => {
                week = Some(Window {
                    label,
                    left_pct,
                    resets,
                    in_icon: true,
                });
            }
            _ => {}
        }
    }

    let reset_credit = result.get("rateLimitResetCredits").and_then(|credits| {
        let count = credits.get("availableCount").and_then(Value::as_u64)? as u32;
        if count == 0 {
            return None;
        }
        let expires_at = credits
            .get("credits")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .filter(|credit| {
                        credit.get("status").and_then(Value::as_str) == Some("available")
                    })
                    .filter_map(|credit| credit.get("expiresAt").and_then(Value::as_i64))
                    .min()
            });
        Some(ResetCredit { count, expires_at })
    });

    let mut windows = Vec::with_capacity(2);
    if let Some(window) = five_hour {
        windows.push(window);
    }
    if let Some(window) = week {
        windows.push(window);
    }
    if windows.is_empty() {
        return Err(failed("the Codex reply has no 5-hour or weekly window"));
    }

    Ok(Quota::Pools {
        pools: vec![Pool {
            name: None,
            windows,
        }],
        reset_credit,
    })
}

pub fn spec(program: &Path, env: &ProbeEnv) -> ProbeSpec {
    ProbeSpec {
        program: program.to_path_buf(),
        args: vec![OsString::from("app-server")],
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Interactive {
            bytes: REQUESTS.as_bytes().to_vec(),
            done: reply_seen,
        },
        timeout: TIMEOUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::vendor_value;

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
        let quota = parse(&fixture("codex.jsonl")).unwrap();
        let windows = windows(&quota);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, Label::FiveHour);
        assert_eq!(windows[0].left_pct, 98);
        assert_eq!(windows[0].resets, Reset::At(1_797_185_231));
        assert_eq!(windows[1].label, Label::Week);
        assert_eq!(windows[1].left_pct, 99);
        assert_eq!(windows[1].resets, Reset::At(1_797_728_594));
        // A single pool reads its lowest window.
        assert_eq!(vendor_value(&quota), Some(98));
        match &quota {
            Quota::Pools { reset_credit, .. } => {
                assert_eq!(
                    *reset_credit,
                    Some(ResetCredit {
                        count: 1,
                        expires_at: Some(1_798_260_596)
                    })
                );
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn an_api_key_has_no_plan_limits() {
        assert_eq!(
            parse(&fixture("codex-api-key.jsonl")).unwrap(),
            Quota::NoPlanLimits
        );
    }

    #[test]
    fn another_error_is_a_failed_read() {
        let body = br#"{"id":2,"error":{"code":-32600,"message":"something else"}}"#;
        assert!(matches!(parse(body), Err(ProbeError::Failed(_))));
        let body = br#"{"id":1,"result":{}}"#;
        assert!(matches!(parse(body), Err(ProbeError::Failed(_))));
    }

    #[test]
    fn windows_come_from_their_duration_not_their_name() {
        let body = br#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":5,"windowDurationMins":10080,"resetsAt":100},"secondary":{"usedPercent":7,"windowDurationMins":300,"resetsAt":200},"odd":{"usedPercent":90,"windowDurationMins":60,"resetsAt":300}}}}"#;
        let quota = parse(body).unwrap();
        let windows = windows(&quota);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, Label::FiveHour);
        assert_eq!(windows[0].left_pct, 93);
        assert_eq!(windows[1].label, Label::Week);
        assert_eq!(windows[1].left_pct, 95);
    }

    #[test]
    fn a_recognised_window_without_a_percent_is_a_failed_read() {
        for body in [
            r#"{"id":2,"result":{"rateLimits":{"primary":{"windowDurationMins":300}}}}"#,
            r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":"5","windowDurationMins":300}}}}"#,
            r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":null,"windowDurationMins":10080}}}}"#,
        ] {
            let error = parse(body.as_bytes()).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{body} gave {error:?}"
            );
        }
    }

    #[test]
    fn no_usable_window_is_a_failed_read() {
        let body = br#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":5,"windowDurationMins":60}}}}"#;
        assert!(matches!(parse(body), Err(ProbeError::Failed(_))));
    }

    #[test]
    fn reset_credit_uses_the_earliest_available_expiry() {
        let body = br#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":300}},"rateLimitResetCredits":{"availableCount":2,"credits":[{"status":"used","expiresAt":10},{"status":"available","expiresAt":900},{"status":"available","expiresAt":500}]}}}"#;
        let quota = parse(body).unwrap();
        match &quota {
            Quota::Pools { reset_credit, .. } => assert_eq!(
                *reset_credit,
                Some(ResetCredit {
                    count: 2,
                    expires_at: Some(500)
                })
            ),
            _ => unreachable!(),
        }
    }

    #[test]
    fn the_spec_keeps_stdin_open_until_the_reply() {
        let env = ProbeEnv {
            home: std::path::PathBuf::from("/Users/user"),
            work_dir: std::path::PathBuf::from("/tmp/work"),
        };
        let spec = spec(Path::new("/usr/local/bin/codex"), &env);
        assert_eq!(spec.args, vec![OsString::from("app-server")]);
        match &spec.input {
            ProbeInput::Interactive { bytes, done } => {
                let text = String::from_utf8_lossy(bytes);
                assert!(text.contains("account/rateLimits/read"));
                assert!(!done(b"{\"id\":1,\"result\":{}}\n"));
                assert!(done(
                    b"{\"id\":1,\"result\":{}}\n{\"id\":2,\"result\":{}}\n"
                ));
                // A partial line must not count as a reply.
                assert!(!done(b"{\"id\":2,\"result\":"));
            }
            _ => panic!("expected an interactive probe"),
        }
    }
}
