mod common;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ai_quota::model::ProbeError;
use ai_quota::probe::*;
use ai_quota::vendors::claude;
use common::*;

fn spec(h: &TempHome, program: &Path, input: ProbeInput) -> ProbeSpec {
    ProbeSpec {
        program: program.to_path_buf(),
        args: vec![],
        env: vec![],
        work_dir: h.path().join("work"),
        input,
        timeout: Duration::from_secs(8),
    }
}

/// Runs `body` as a script with no input.
fn sh(h: &TempHome, body: &str) -> Result<Vec<u8>, ProbeError> {
    let p = h.script("fake", body);
    run(&spec(h, &p, ProbeInput::Null))
}

fn quickly<T>(f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    assert!(start.elapsed() < Duration::from_secs(6), "took {:?}", start.elapsed());
    out
}

#[test]
fn limits() {
    assert_eq!(TIMEOUT, Duration::from_secs(20));
    assert_eq!(OUTPUT_CAP, 256 * 1024);
}

#[test]
fn returns_stdout_and_drops_stderr() {
    let h = TempHome::new("stdout");
    assert_eq!(sh(&h, "echo out; echo err >&2"), Ok(b"out\n".to_vec()));
}

#[test]
fn passes_arguments_and_extra_environment() {
    let h = TempHome::new("args");
    let p = h.script("fake", "for a in \"$@\"; do echo \"[$a]\"; done; echo \"$EXTRA\"");
    let mut s = spec(&h, &p, ProbeInput::Null);
    s.args = ["one two", "", "$HOME"].map(OsString::from).to_vec();
    s.env = vec![("EXTRA".into(), "yes".into())];
    assert_eq!(run(&s), Ok(b"[one two]\n[]\n[$HOME]\nyes\n".to_vec()));
}

#[test]
fn creates_and_uses_the_work_folder() {
    let h = TempHome::new("cwd");
    let p = h.script("fake", "/bin/pwd -P");
    let mut s = spec(&h, &p, ProbeInput::Null);
    s.work_dir = h.path().join("a/b c/work");
    let out = run(&s).unwrap();
    assert_eq!(String::from_utf8(out).unwrap().trim_end(), s.work_dir.to_str().unwrap());
}

#[test]
fn environment_is_cleared_and_set() {
    let h = TempHome::new("env");
    let program = h.script("bin/claude", "exec /usr/bin/env");
    let env = ProbeEnv {
        home: h.path().to_path_buf(),
        work_dir: h.path().join("work"),
    };
    let out = run(&claude::spec(&program, &env)).unwrap();
    let mut vars: BTreeMap<String, String> = String::from_utf8(out)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    for added_by_sh in ["PWD", "OLDPWD", "SHLVL", "_", "__CF_USER_TEXT_ENCODING"] {
        vars.remove(added_by_sh);
    }
    assert_eq!(
        vars.keys().map(String::as_str).collect::<Vec<_>>(),
        ["HOME", "LANG", "LOGNAME", "PATH", "TMPDIR", "USER"]
    );
    assert_eq!(vars["HOME"], h.path().to_str().unwrap());
    assert_eq!(vars["LANG"], "en_US.UTF-8");
    assert_eq!(
        vars["PATH"],
        format!(
            "{}:{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
            h.path().join("bin").display(),
            h.path().join(".local/bin").display()
        )
    );
}

#[test]
fn parent_environment_does_not_leak() {
    let h = TempHome::new("leak");
    // Any inherited variable that neither the probe nor sh sets.
    let ours = ["HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "PATH", "PWD", "OLDPWD", "SHLVL", "_"];
    let name = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .find(|k| {
            !ours.contains(&k.as_str())
                && k.chars().all(|c| c.is_ascii_uppercase() || c == '_')
        })
        .expect("the test process has no other variable");
    let out = sh(&h, "exec /usr/bin/env").unwrap();
    let out = String::from_utf8_lossy(&out);
    assert!(!out.lines().any(|l| l.starts_with(&format!("{name}="))), "{name} leaked");
}

#[test]
fn nonzero_exit_without_output_fails() {
    let h = TempHome::new("exit");
    assert_failed(sh(&h, "echo boom >&2; exit 3"));
}

#[test]
fn nonzero_exit_with_output_returns_it() {
    let h = TempHome::new("exit-out");
    assert_eq!(sh(&h, "echo '{\"e\":1}'; exit 1"), Ok(b"{\"e\":1}\n".to_vec()));
}

#[test]
fn spawn_errors_fail() {
    let h = TempHome::new("spawn");
    let missing = h.path().join("missing");
    assert_failed(run(&spec(&h, &missing, ProbeInput::Null)));
    let plain = h.file("plain", "#!/bin/sh\necho no\n");
    assert_failed(run(&spec(&h, &plain, ProbeInput::Null)));
}

#[test]
fn null_input_is_at_end_of_file() {
    let h = TempHome::new("null");
    assert_eq!(quickly(|| sh(&h, "exec /bin/cat")), Ok(vec![]));
}

#[test]
fn bytes_are_written_and_stdin_closed() {
    let h = TempHome::new("bytes");
    let p = h.script("fake", "exec /bin/cat");
    let data = vec![b'x'; 100_000];
    let s = spec(&h, &p, ProbeInput::Bytes(data.clone()));
    assert_eq!(quickly(|| run(&s)), Ok(data));
}

fn ready(out: &[u8]) -> bool {
    out.windows(5).any(|w| w == b"READY")
}

#[test]
fn interactive_keeps_stdin_open_and_stops_when_done() {
    let h = TempHome::new("interactive");
    // The background cat prints EOF if stdin is closed before READY.
    let p = h.script(
        "fake",
        "read -r line; echo \"got $line\"\nexec 3<&0\n(/bin/cat <&3 >/dev/null; echo EOF) &\n\
         /bin/sleep 1; echo READY; /bin/sleep 30",
    );
    let s = spec(&h, &p, ProbeInput::Interactive { bytes: b"hello\n".to_vec(), done: ready });
    let out = quickly(|| run(&s)).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "got hello\nREADY\n");
}

/// A script body that starts a long sleeper, records its pid, then runs `end`.
fn with_grandchild(h: &TempHome, redirect: &str, end: &str) -> (PathBuf, String) {
    let pid = h.path().join("pid");
    let body = format!("/bin/sleep 30 {redirect} &\necho $! > '{}'\n{end}", pid.display());
    (pid, body)
}

#[test]
fn timeout_fails_and_kills_the_group() {
    let h = TempHome::new("timeout");
    let (pid, body) = with_grandchild(&h, "", "echo partial\n/bin/sleep 30");
    let p = h.script("fake", &body);
    let mut s = spec(&h, &p, ProbeInput::Null);
    s.timeout = Duration::from_secs(2);
    assert_failed(quickly(|| run(&s)));
    assert_process_dies(&pid);
}

#[test]
fn short_timeout_is_honoured() {
    let h = TempHome::new("short");
    let p = h.script("fake", "exec /bin/sleep 30");
    let mut s = spec(&h, &p, ProbeInput::Null);
    s.timeout = Duration::from_millis(300);
    assert_failed(quickly(|| run(&s)));
}

#[test]
fn timeout_covers_the_stdin_write() {
    let h = TempHome::new("stdin-timeout");
    let p = h.script("fake", "exec /bin/sleep 30");
    let mut s = spec(&h, &p, ProbeInput::Bytes(vec![0; 4 << 20]));
    s.timeout = Duration::from_millis(500);
    assert_failed(quickly(|| run(&s)));
}

#[test]
fn output_at_the_cap_is_kept() {
    let h = TempHome::new("cap");
    let out = sh(&h, "exec /usr/bin/head -c 262144 /dev/zero").unwrap();
    assert_eq!(out.len(), OUTPUT_CAP);
}

#[test]
fn output_over_the_cap_fails() {
    let h = TempHome::new("cap-over");
    assert_failed(sh(&h, "exec /usr/bin/head -c 262145 /dev/zero"));
}

#[test]
fn endless_output_fails_quickly_and_kills_the_group() {
    let h = TempHome::new("yes");
    let (pid, body) = with_grandchild(&h, "", "exec /usr/bin/yes");
    assert_failed(quickly(|| sh(&h, &body)));
    assert_process_dies(&pid);
}

#[test]
fn grandchild_that_outlives_its_parent_is_killed() {
    let h = TempHome::new("orphan");
    let (pid, body) = with_grandchild(&h, ">/dev/null 2>&1", "echo ok");
    assert_eq!(quickly(|| sh(&h, &body)), Ok(b"ok\n".to_vec()));
    assert_process_dies(&pid);
}

#[test]
fn grandchild_holding_stdout_does_not_block() {
    let h = TempHome::new("holder");
    let (pid, body) = with_grandchild(&h, "", "echo ok");
    assert_eq!(quickly(|| sh(&h, &body)), Ok(b"ok\n".to_vec()));
    assert_process_dies(&pid);
}

#[test]
fn grandchild_is_killed_after_a_failure() {
    let h = TempHome::new("orphan-fail");
    let (pid, body) = with_grandchild(&h, "", "exit 1");
    assert_failed(quickly(|| sh(&h, &body)));
    assert_process_dies(&pid);
}
