use std::ffi::OsString;
use std::path::Path;

use serde_json::Value;

use std::time::Duration;

use crate::model::{Activity, Label, Pool, ProbeError, Quota, Reset, ResetCredit, Window};
use crate::probe::{ProbeEnv, ProbeInput, ProbeSpec, TIMEOUT};

// The API-key output shape for Quota::NoPlanLimits is unverified: it is
// expected to be a JSON-RPC error on id 2 asking for ChatGPT authentication.
const REQUESTS: &str = concat!(
    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"tada","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#""}}}"#,
    "\n",
    r#"{"method":"initialized"}"#,
    "\n",
    r#"{"id":2,"method":"account/rateLimits/read"}"#,
    "\n",
);

fn failed(reason: &str) -> ProbeError {
    ProbeError::Failed(reason.to_string())
}

/// True for a JSON-RPC response to request id 2: an object with id 2, no
/// `method`, and either a `result` or a non-null `error`. A notification that
/// happens to carry id 2, or `"error": null`, is not a reply.
fn is_reply_to_limits(value: &Value) -> bool {
    value.get("id").and_then(Value::as_i64) == Some(2)
        && value.get("method").is_none()
        && (value.get("result").is_some()
            || value.get("error").is_some_and(|error| !error.is_null()))
}

fn limits_reply(bytes: &[u8]) -> Option<Value> {
    String::from_utf8_lossy(bytes)
        .lines()
        // Most notifications have no id. An escaped field name may still
        // decode to "id", so let the JSON parser decide in that case.
        .filter(|line| line.contains("\"id\"") || line.contains('\\'))
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find(is_reply_to_limits)
}

fn reply_seen(bytes: &[u8]) -> bool {
    limits_reply(bytes).is_some()
}

pub fn parse(bytes: &[u8]) -> Result<Quota, ProbeError> {
    let reply =
        limits_reply(bytes).ok_or_else(|| failed("Codex did not answer the limits request"))?;

    if let Some(error) = reply.get("error").filter(|error| !error.is_null()) {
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
        // Below zero is not a value the service can mean, so refuse it; above
        // 100 is clamped to 0% left by left_from_used.
        if used < 0.0 {
            return Err(failed("a Codex window has a negative used percent"));
        }
        let left_pct = crate::model::left_from_used(used)
            .ok_or_else(|| failed("a Codex window has an unreadable used percent"))?;
        let resets = match window.get("resetsAt").and_then(Value::as_i64) {
            Some(at) => Reset::At(at),
            None => Reset::Unknown,
        };
        let read = Window {
            label,
            left_pct,
            resets,
            in_icon: true,
        };
        match read.label {
            Label::FiveHour => {
                if five_hour.is_some() {
                    return Err(failed("the Codex reply has two 5-hour windows"));
                }
                five_hour = Some(read);
            }
            Label::Week => {
                if week.is_some() {
                    return Err(failed("the Codex reply has two weekly windows"));
                }
                week = Some(read);
            }
            _ => {}
        }
    }

    let reset_credit = result.get("rateLimitResetCredits").and_then(|credits| {
        let count = u32::try_from(credits.get("availableCount")?.as_u64()?).ok()?;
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
        extra_credits: None,
    })
}

/// The threads read for the Today line: one page, newest first, from Codex's
/// own index rather than its transcripts. Interactive sessions and `codex exec`
/// runs count; sub-agents do not.
const THREAD_PAGE: usize = 100;
const ACTIVITY_REQUESTS: &str = concat!(
    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"tada","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#""}}}"#,
    "\n",
    r#"{"method":"initialized"}"#,
    "\n",
    r#"{"id":2,"method":"thread/list","params":{"sortKey":"updated_at","limit":100,"#,
    r#""useStateDbOnly":true,"sourceKinds":["cli","vscode","exec"]}}"#,
    "\n",
);

/// A thread page carries each thread's preview text, so it can run to
/// megabytes. A reply over this is not counted.
pub const ACTIVITY_CAP: usize = 8 * 1024 * 1024;

/// Looks at complete lines only, so a long reply is scanned once rather than
/// again with every chunk that extends it.
fn thread_reply_seen(bytes: &[u8]) -> bool {
    let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else {
        return false;
    };
    reply_seen(&bytes[..end])
}

pub fn activity_spec(program: &Path, env: &ProbeEnv) -> ProbeSpec {
    ProbeSpec {
        program: program.to_path_buf(),
        args: vec![OsString::from("app-server")],
        env: vec![(OsString::from("HOME"), env.home.as_os_str().to_os_string())],
        work_dir: env.work_dir.clone(),
        input: ProbeInput::Interactive {
            bytes: ACTIVITY_REQUESTS.as_bytes().to_vec(),
            done: thread_reply_seen,
        },
        timeout: Duration::from_secs(10),
    }
}

/// Threads updated in the 24 hours before `now`. A full page of them is
/// `more`, since the next page may hold others.
pub fn parse_activity(bytes: &[u8], now: i64) -> Option<Activity> {
    let reply = limits_reply(bytes)?;
    let result = reply.get("result")?;
    let threads = result.get("data")?.as_array()?;
    let since = now - 24 * 60 * 60;
    let sessions = threads
        .iter()
        .filter(|thread| {
            thread
                .get("updatedAt")
                .and_then(Value::as_i64)
                .is_some_and(|at| at >= since)
        })
        .count();
    let more = sessions >= THREAD_PAGE
        && result
            .get("nextCursor")
            .is_some_and(|cursor| !cursor.is_null());
    Some(Activity {
        sessions: u32::try_from(sessions).ok()?,
        more,
        requests: None,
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
        // The 5-hour window is the shown value; the weekly window plays no part.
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
    fn a_large_reset_count_does_not_wrap() {
        let text = include_str!("../../tests/fixtures/codex.jsonl")
            .replace(r#""availableCount":1"#, r#""availableCount":4294967297"#);
        assert!(matches!(
            parse(text.as_bytes()),
            Ok(Quota::Pools {
                reset_credit: None,
                ..
            })
        ));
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
    fn only_a_response_to_id_two_is_a_reply() {
        assert!(reply_seen(br#"{"id":2,"result":{}}"#));
        assert!(reply_seen(br#"{"i\u0064":2,"result":{}}"#));
        assert!(reply_seen(br#"{"id":2,"error":{"message":"x"}}"#));
        assert!(!reply_seen(
            br#"{"id":2,"method":"account/rateLimits/read","result":{}}"#
        ));
        assert!(!reply_seen(br#"{"id":2,"error":null}"#));
        assert!(!reply_seen(br#"{"id":1,"result":{}}"#));
        assert!(parse(br#"{"id":2,"result":{},"error":null}"#).is_err());
    }

    #[test]
    fn a_null_error_is_not_an_error() {
        let body = br#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":5,"windowDurationMins":300}}},"error":null}"#;
        assert_eq!(windows(&parse(body).unwrap())[0].left_pct, 95);
        // A notification carrying id 2 is skipped in favour of the response.
        let body = br#"{"id":2,"method":"account/rateLimits/read","result":{}}
{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":5,"windowDurationMins":300}}}}"#;
        assert_eq!(windows(&parse(body).unwrap())[0].left_pct, 95);
    }

    #[test]
    fn a_second_window_of_the_same_length_is_ambiguous() {
        for body in [
            r#"{"id":2,"result":{"rateLimits":{"a":{"usedPercent":5,"windowDurationMins":300},"b":{"usedPercent":6,"windowDurationMins":300}}}}"#,
            r#"{"id":2,"result":{"rateLimits":{"a":{"usedPercent":5,"windowDurationMins":10080},"b":{"usedPercent":6,"windowDurationMins":10080}}}}"#,
        ] {
            let error = parse(body.as_bytes()).unwrap_err();
            assert!(
                matches!(error, ProbeError::Failed(_)),
                "{body} gave {error:?}"
            );
        }
    }

    #[test]
    fn impossible_percentages_are_refused_or_clamped() {
        let negative = br#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":-0.5,"windowDurationMins":300}}}}"#;
        assert!(matches!(parse(negative), Err(ProbeError::Failed(_))));
        // Above 100 is not refused: it is a used-up window, 0% left.
        let over = br#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":150,"windowDurationMins":300}}}}"#;
        assert_eq!(windows(&parse(over).unwrap())[0].left_pct, 0);
    }

    #[test]
    fn the_client_is_named_tada() {
        let mut lines = REQUESTS.lines();
        let first: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        let client = &first["params"]["clientInfo"];
        assert_eq!(client["name"], "tada");
        assert_eq!(client["version"], env!("CARGO_PKG_VERSION"));
        let rest: Vec<&str> = lines.collect();
        assert_eq!(
            rest,
            vec![
                r#"{"method":"initialized"}"#,
                r#"{"id":2,"method":"account/rateLimits/read"}"#,
            ]
        );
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
                // A partial line, a notification and a null error are not replies.
                assert!(!done(b"{\"id\":2,\"result\":"));
                assert!(!done(b"{\"id\":2,\"method\":\"x\",\"result\":{}}\n"));
                assert!(!done(b"{\"id\":2,\"error\":null}\n"));
            }
            _ => panic!("expected an interactive probe"),
        }
    }
}
