mod common;

use std::cell::RefCell;
use std::path::PathBuf;

use ai_quota::detect::*;
use ai_quota::model::Vendor;
use common::*;

const AUTH: &str = ".pi/agent/auth.json";

/// Runs detect with a recording shell that knows the `found` programs.
fn look(h: &TempHome, found: &[(&str, PathBuf)]) -> (Vec<Installed>, Vec<String>) {
    let asked = RefCell::new(Vec::new());
    let shell = |name: &str| {
        asked.borrow_mut().push(name.to_string());
        found.iter().find(|f| f.0 == name).map(|f| f.1.clone())
    };
    let out = detect(h.path(), &[h.path().join("bin"), h.path().join("bin2")], &shell);
    let mut asked = asked.into_inner();
    asked.sort();
    (out, asked)
}

/// Holds whether "once" means once per program or once in all.
fn assert_asked_sparingly(asked: &[String]) {
    assert!(!asked.is_empty(), "the login shell was not asked");
    assert!(asked.windows(2).all(|w| w[0] != w[1]), "asked twice: {asked:?}");
    assert!(
        asked.iter().all(|n| ["agy", "claude", "codex"].contains(&n.as_str())),
        "{asked:?}"
    );
}

fn markers(h: &TempHome) {
    h.dir(".claude");
    h.file(".codex/auth.json", "{}");
    h.dir(".gemini/antigravity-cli");
}

fn installed(vendor: Vendor, program: Option<PathBuf>) -> Installed {
    Installed { vendor, program }
}

#[test]
fn empty_home() {
    let h = TempHome::new("empty");
    assert_eq!(look(&h, &[]), (vec![], vec![]));
}

#[test]
fn everything_in_fixed_order_without_the_shell() {
    let h = TempHome::new("all");
    markers(&h);
    h.file(AUTH, r#"{"deepseek":{"key":"sk-test"}}"#);
    let agy = h.script("bin/agy", "exit 0");
    let codex = h.script("bin2/codex", "exit 0");
    let claude = h.script("bin/claude", "exit 0");
    let (out, asked) = look(&h, &[]);
    assert_eq!(
        out,
        vec![
            installed(Vendor::Claude, Some(claude)),
            installed(Vendor::Codex, Some(codex)),
            installed(Vendor::Antigravity, Some(agy)),
            installed(Vendor::DeepSeek, None),
        ]
    );
    assert!(asked.is_empty(), "{asked:?}");
}

#[test]
fn programs_without_setup_do_not_count() {
    let h = TempHome::new("nosetup");
    for p in ["claude", "codex", "agy"] {
        h.script(&format!("bin/{p}"), "exit 0");
    }
    // A Codex folder without auth.json, and a Gemini folder without the CLI's own.
    h.file(".codex/config.toml", "");
    h.dir(".gemini");
    assert_eq!(look(&h, &[]), (vec![], vec![]));
}

#[test]
fn the_shell_finds_a_program_outside_the_folders() {
    let h = TempHome::new("shell");
    h.dir(".claude");
    let claude = h.script("elsewhere/claude", "exit 0");
    let (out, asked) = look(&h, &[("claude", claude.clone())]);
    assert_eq!(out, vec![installed(Vendor::Claude, Some(claude))]);
    assert_eq!(asked, ["claude"]);
}

#[test]
fn the_program_must_be_an_executable_file() {
    let h = TempHome::new("exec");
    markers(&h);
    h.file("bin/claude", "#!/bin/sh\n");
    h.dir("bin/codex");
    let plain = h.file("elsewhere/agy", "#!/bin/sh\n");
    let (out, asked) = look(&h, &[("agy", plain)]);
    assert_eq!(out, vec![]);
    assert_asked_sparingly(&asked);
}

#[test]
fn codex_auth_is_never_opened() {
    let h = TempHome::new("locked");
    let auth = h.file(".codex/auth.json", "not even json");
    chmod(&auth, 0o000);
    let codex = h.script("bin/codex", "exit 0");
    assert_eq!(look(&h, &[]).0, vec![installed(Vendor::Codex, Some(codex))]);
}

#[test]
fn deepseek_needs_a_deepseek_object() {
    let h = TempHome::new("pi");
    for auth in ["{}", r#"{"openai":{}}"#, r#"{"deepseek":"x"}"#, "not json"] {
        h.file(AUTH, auth);
        assert_eq!(look(&h, &[]), (vec![], vec![]), "{auth}");
    }
    let marker = h.path().join("ran");
    h.file(
        AUTH,
        format!(r#"{{"deepseek":{{"key":"!/usr/bin/touch {}"}}}}"#, marker.display()),
    );
    assert_eq!(look(&h, &[]).0, vec![installed(Vendor::DeepSeek, None)]);
    assert!(!marker.exists());
}

#[test]
fn search_folders() {
    let h = TempHome::new("dirs");
    let mut got = search_dirs(h.path());
    got.sort();
    let mut want = vec![
        h.path().join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn pi_refuses_oversized_files_and_non_regular_inputs() {
    let h = TempHome::new("pi-bounds");
    let path = h.file(AUTH, r#"{"deepseek":{"key":"!disabled"}}"#);
    let mut previous = look(&h, &[]).0;
    assert_eq!(previous.len(), 1);
    let env = ai_quota::probe::ProbeEnv {
        home: h.path().into(),
        work_dir: h.path().join("work"),
    };
    let check_unreadable = || {
        assert!(look(&h, &[]).0.is_empty());
        assert!(matches!(
            ai_quota::vendors::deepseek::spec(h.path(), &env),
            Err(ai_quota::model::ProbeError::Failed(_))
        ));
    };

    // Syntactically valid, one byte over the limit.
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    let padding = 16 * 1024 * 1024 + 1 - file.metadata().unwrap().len() as usize;
    file.write_all(&vec![b' '; padding]).unwrap();
    drop(file);
    check_unreadable();
    assert!(!ai_quota::detect::recheck_pi(h.path(), &mut previous));
    assert_eq!(previous.len(), 1);

    std::fs::remove_file(&path).unwrap();
    assert!(std::process::Command::new("/usr/bin/mkfifo").arg(path).status().unwrap().success());
    check_unreadable();
}
