mod common;

use std::fs;
use std::time::{Duration, Instant};

use ai_quota::model::*;
use ai_quota::refresh::*;
use common::*;

const NOW: i64 = 1_797_170_400;
const PAUSED: &str =
    "Claude reads are paused: the last one was not free. Restart Tada to try again.";

#[test]
fn which_triggers_refresh() {
    let now = at(NOW);
    let ago = |s| Some(now - Duration::from_secs(s));
    let triggers: [fn() -> Trigger; 5] = [
        || Trigger::Launch,
        || Trigger::Timer,
        || Trigger::MenuOpened,
        || Trigger::Manual,
        || Trigger::Wake,
    ];
    for t in triggers {
        assert!(!should_refresh(t(), true, None, now));
        assert!(!should_refresh(t(), true, ago(100_000), now));
        assert!(should_refresh(t(), false, None, now));
    }
    for last in [ago(0), ago(100_000)] {
        assert!(should_refresh(Trigger::Launch, false, last, now));
        assert!(should_refresh(Trigger::Timer, false, last, now));
        assert!(should_refresh(Trigger::Manual, false, last, now));
    }
    assert!(!should_refresh(Trigger::MenuOpened, false, ago(60), now));
    assert!(should_refresh(Trigger::MenuOpened, false, ago(61), now));
    assert!(!should_refresh(Trigger::Wake, false, ago(900), now));
    assert!(should_refresh(Trigger::Wake, false, ago(901), now));
}

fn reading(pct: u8) -> Reading {
    Reading { quota: percent(pct), read_at: at(NOW) }
}

#[test]
fn apply_detected_keeps_readings_and_order() {
    let mut rows = Vec::new();
    apply(&mut rows, &Event::Detected(vec![Vendor::Codex, Vendor::DeepSeek]));
    assert_eq!(rows, vec![unread(Vendor::Codex), unread(Vendor::DeepSeek)]);
    apply(&mut rows, &Event::Finished(Vendor::Codex, Ok(reading(40))));
    apply(&mut rows, &Event::Detected(vec![Vendor::Claude, Vendor::Codex]));
    assert_eq!(
        rows,
        vec![unread(Vendor::Claude), row(Vendor::Codex, percent(40), NOW)]
    );
}

#[test]
fn apply_finished() {
    let mut rows = vec![unread(Vendor::Claude)];
    let failed = ProbeError::Failed("x".into());
    apply(&mut rows, &Event::Finished(Vendor::Claude, Err(failed.clone())));
    assert_eq!(rows[0].last_good, None);
    assert_eq!(rows[0].error, Some(failed.clone()));
    apply(&mut rows, &Event::Finished(Vendor::Claude, Ok(reading(70))));
    assert_eq!(rows[0], row(Vendor::Claude, percent(70), NOW));
    apply(&mut rows, &Event::Finished(Vendor::Claude, Err(failed.clone())));
    assert_eq!(rows[0].last_good, Some(reading(70)));
    assert_eq!(rows[0].error, Some(failed));
    let before = rows.clone();
    apply(&mut rows, &Event::Started(Vendor::Claude));
    apply(&mut rows, &Event::Done(at(NOW)));
    assert_eq!(rows, before);
}

const CLAUDE: &str = include_str!("fixtures/claude.json");
const NOT_FREE: &str = include_str!("fixtures/claude-not-free.json");
const CODEX: &str = include_str!("fixtures/codex.jsonl");
const AGY: &str = include_str!("fixtures/antigravity.json");

/// A temporary home with fake CLIs. Each one logs to `log` and flags overlap.
struct Fakes {
    h: TempHome,
}

impl Fakes {
    fn new(name: &str) -> Self {
        let h = TempHome::new(name);
        h.file("out/claude", CLAUDE);
        h.file("out/codex", CODEX);
        h.file("out/agy", AGY);
        Fakes { h }
    }

    /// A quoted path inside the home, for use in a script.
    fn p(&self, rel: &str) -> String {
        format!("'{}'", self.h.path().join(rel).display())
    }

    fn enter(&self, name: &str) -> String {
        format!(
            "/bin/mkdir {} 2>/dev/null || echo OVERLAP >> {log}\necho {name} >> {log}\n/bin/sleep 0.2",
            self.p("lock"),
            log = self.p("log"),
        )
    }

    fn leave(&self) -> String {
        format!("/bin/rmdir {}", self.p("lock"))
    }

    fn claude(&self, choose_output: &str) {
        self.h.dir(".claude");
        self.h.script(
            "bin/claude",
            &format!(
                "{}\nout={}\n{choose_output}\n{}\n/bin/cat \"$out\"",
                self.enter("claude"),
                self.p("out/claude"),
                self.leave()
            ),
        );
    }

    fn codex(&self) {
        self.h.file(".codex/auth.json", "{}");
        self.h.script(
            "bin/codex",
            &format!(
                "{}\nwhile read -r line; do\n  case \"$line\" in *rateLimits*|*thread/list*) break ;; esac\ndone\n\
                 {}\ncase \"$line\" in\n  *thread/list*) echo '{{\"id\":2,\"result\":{{\"data\":\
                 [{{\"updatedAt\":'$(/bin/date +%s)'}}],\"nextCursor\":null}}}}' ;;\n  \
                 *) /bin/cat {} ;;\nesac\nexec /bin/sleep 30",
                self.enter("codex"),
                self.leave(),
                self.p("out/codex")
            ),
        );
    }

    fn agy(&self) {
        self.h.dir(".gemini/antigravity-cli");
        self.h.script(
            "bin/agy",
            &format!(
                "{}\n{}\nif [ \"$1\" = conversations ]; then\n  \
                 echo 'Saved conversations: 1 (total 1.0 KB)'\n  \
                 echo \"00000000-0000-0000-0000-000000000000  1.0 KB    $(/bin/date '+%Y-%m-%d %H:%M')  idle    Test\"\n\
                 else /bin/cat {}; fi",
                self.enter("agy"),
                self.leave(),
                self.p("out/agy")
            ),
        );
    }

    /// A command key, so that no refresh ever reaches curl or the network.
    fn deepseek(&self) {
        let cmd = format!("!/usr/bin/touch {}", self.h.path().join("ran").display());
        self.h.file(
            ".pi/agent/auth.json",
            serde_json::json!({"deepseek": {"key": cmd}}).to_string(),
        );
    }

    fn refresher(&self) -> Refresher {
        Refresher::with_search(self.h.path().to_path_buf(), vec![self.h.path().join("bin")])
    }

    fn log(&self) -> Vec<String> {
        fs::read_to_string(self.h.path().join("log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

fn refresh(r: &mut Refresher, t: Trigger, rows: &mut Vec<Row>) -> Vec<Event> {
    let mut events = Vec::new();
    r.run_once(t, &mut |e| {
        apply(rows, &e);
        events.push(e);
    });
    events
}

fn describe(e: &Event) -> String {
    match e {
        Event::Detected(v) => format!("detected {v:?}"),
        Event::Programs(p) => format!(
            "programs {:?}",
            p.iter().map(|(v, _)| *v).collect::<Vec<_>>()
        ),
        Event::Started(v) => format!("start {v:?}"),
        Event::Finished(v, Ok(_)) => format!("ok {v:?}"),
        Event::Finished(v, Err(_)) => format!("err {v:?}"),
        Event::Activity(v, a) => format!("activity {v:?} {}", a.sessions),
        Event::Done(_) => "done".into(),
    }
}

fn vendors(rows: &[Row]) -> Vec<Vendor> {
    rows.iter().map(|r| r.vendor).collect()
}

fn result_of(events: &[Event], vendor: Vendor) -> Result<Reading, ProbeError> {
    events
        .iter()
        .find_map(|e| match e {
            Event::Finished(v, r) if *v == vendor => Some(r.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{vendor:?} did not finish"))
}

#[test]
fn one_probe_at_a_time_in_vendor_order() {
    let f = Fakes::new("order");
    f.claude("");
    f.codex();
    f.agy();
    f.deepseek();
    let mut rows = Vec::new();
    let start = Instant::now();
    let events = refresh(&mut f.refresher(), Trigger::Launch, &mut rows);
    // The Codex fake sleeps 30 s after replying.
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    let seen: Vec<String> = events.iter().map(describe).collect();
    assert_eq!(seen[0], "detected [Claude, Codex, Antigravity, DeepSeek]");
    assert_eq!(seen[1], "programs [Claude, Codex, Antigravity]");
    assert_eq!(seen.last().unwrap(), "done");
    let finished: Vec<&String> = seen
        .iter()
        .filter(|e| e.starts_with("ok ") || e.starts_with("err "))
        .collect();
    assert_eq!(finished, ["ok Claude", "ok Codex", "ok Antigravity", "err DeepSeek"]);
    // Each CLI starts right before it finishes. DeepSeek has nothing to start here.
    for v in ["Claude", "Codex", "Antigravity"] {
        let i = seen.iter().position(|e| *e == format!("ok {v}")).unwrap();
        assert_eq!(seen[i - 1], format!("start {v}"), "{seen:?}");
    }
    // Codex and Antigravity each run once more, to count sessions.
    assert_eq!(f.log(), ["claude", "codex", "codex", "agy", "agy"]);
    let activity: Vec<&String> = seen.iter().filter(|e| e.starts_with("activity ")).collect();
    assert_eq!(
        activity,
        ["activity Claude 6", "activity Codex 1", "activity Antigravity 1"]
    );
    assert_eq!(vendors(&rows), FOUR);
    assert_eq!(
        rows[3].error,
        Some(ProbeError::Notice("Key is stored by a command, not supported".into()))
    );
    assert!(!f.h.path().join("ran").exists(), "the key command was run");
}

#[test]
fn probes_run_in_an_empty_folder_of_the_app() {
    let f = Fakes::new("workdir");
    f.claude(&format!("/bin/pwd -P > {}\n/bin/ls -A > {}", f.p("cwd"), f.p("ls")));
    refresh(&mut f.refresher(), Trigger::Launch, &mut Vec::new());
    let cwd = fs::read_to_string(f.h.path().join("cwd")).unwrap();
    let app = f.h.path().join("Library/Application Support/Tada");
    assert!(cwd.trim_end().starts_with(app.to_str().unwrap()), "{cwd}");
    assert_eq!(fs::read_to_string(f.h.path().join("ls")).unwrap(), "");
}

#[test]
fn removed_cli_goes_at_the_next_manual_refresh() {
    let f = Fakes::new("remove");
    f.claude("");
    f.codex();
    let mut r = f.refresher();
    let mut rows = Vec::new();
    refresh(&mut r, Trigger::Launch, &mut rows);
    assert_eq!(vendors(&rows), [Vendor::Claude, Vendor::Codex]);

    // The timer reuses the last detection: a new CLI is not seen, a removed one fails.
    fs::remove_file(f.h.path().join("bin/claude")).unwrap();
    f.agy();
    let events = refresh(&mut r, Trigger::Timer, &mut rows);
    assert!(matches!(result_of(&events, Vendor::Claude), Err(ProbeError::Failed(_))));
    assert_eq!(vendors(&rows), [Vendor::Claude, Vendor::Codex]);
    assert!(rows[0].last_good.is_some());

    refresh(&mut r, Trigger::Manual, &mut rows);
    assert_eq!(vendors(&rows), [Vendor::Codex, Vendor::Antigravity]);
}

#[test]
fn pi_keys_are_checked_again_at_every_refresh() {
    // A command key is refused before anything runs, so no test calls a server.
    const DEEPSEEK: &str = r#""deepseek":{"key":"!x"}"#;
    const MOONSHOT: &str = r#""moonshotai":{"key":"!x"}"#;
    const AUTH: &str = ".pi/agent/auth.json";
    let f = Fakes::new("pi-keys");
    f.claude("");
    f.h.file(AUTH, format!("{{{DEEPSEEK},{MOONSHOT}}}"));
    let mut r = f.refresher();
    let mut rows = Vec::new();
    let all = [Vendor::Claude, Vendor::DeepSeek, Vendor::Moonshot];
    refresh(&mut r, Trigger::Launch, &mut rows);
    assert_eq!(vendors(&rows), all);

    // A key removed with `pi auth logout` takes its vendor with it.
    f.h.file(AUTH, format!("{{{DEEPSEEK}}}"));
    let events = refresh(&mut r, Trigger::MenuOpened, &mut rows);
    assert_eq!(vendors(&rows), all[..2]);
    assert!(!events.iter().any(|e| matches!(e, Event::Started(Vendor::Moonshot))));
    assert!(rows[0].last_good.is_some());

    // A new key shows up by itself, in the vendor order.
    f.h.file(AUTH, format!("{{{MOONSHOT},{DEEPSEEK}}}"));
    refresh(&mut r, Trigger::Timer, &mut rows);
    assert_eq!(vendors(&rows), all);

    // A half-written file says nothing about the keys.
    f.h.file(AUTH, "{");
    refresh(&mut r, Trigger::Timer, &mut rows);
    assert_eq!(vendors(&rows), all);

    // Redetecting CLIs manually must also preserve the Pi rows during a rewrite.
    for _ in 0..2 {
        refresh(&mut r, Trigger::Manual, &mut rows);
        assert_eq!(vendors(&rows), all);
        assert!(rows[1..].iter().all(|row| row.error.is_some()));
    }

    fs::remove_file(f.h.path().join(AUTH)).unwrap();
    refresh(&mut r, Trigger::Wake, &mut rows);
    assert_eq!(vendors(&rows), [Vendor::Claude]);
}

#[test]
fn the_first_refresh_detects_whatever_the_trigger() {
    let f = Fakes::new("first");
    f.claude("");
    let mut rows = Vec::new();
    refresh(&mut f.refresher(), Trigger::Timer, &mut rows);
    assert_eq!(vendors(&rows), [Vendor::Claude]);
    assert!(rows[0].last_good.is_some());
}

#[test]
fn not_free_stops_claude_for_good() {
    let f = Fakes::new("notfree");
    f.h.file("out/notfree", NOT_FREE);
    // Only the first run costs money.
    f.claude(&format!(
        "if [ ! -e {flag} ]; then : > {flag}; out={}; fi",
        f.p("out/notfree"),
        flag = f.p("flag")
    ));
    f.agy();
    let mut r = f.refresher();
    let mut rows = Vec::new();
    for t in [Trigger::Launch, Trigger::Timer, Trigger::Manual, Trigger::Manual] {
        let events = refresh(&mut r, t, &mut rows);
        assert_eq!(
            result_of(&events, Vendor::Claude),
            Err(ProbeError::NotFree(PAUSED.into()))
        );
        assert!(result_of(&events, Vendor::Antigravity).is_ok());
    }
    assert_eq!(f.log().iter().filter(|l| *l == "claude").count(), 1);
    assert_eq!(rows[0].error, Some(ProbeError::NotFree(PAUSED.into())));
}

#[test]
fn network_failure_keeps_the_old_numbers() {
    let f = Fakes::new("offline");
    f.claude(&format!(
        "if [ -e {flag} ]; then {}; exit 1; fi",
        f.leave(),
        flag = f.p("offline")
    ));
    f.agy();
    let mut r = f.refresher();
    let mut rows = Vec::new();
    refresh(&mut r, Trigger::Launch, &mut rows);
    let good: Vec<_> = rows.iter().map(|r| r.last_good.clone()).collect();
    assert!(good.iter().all(Option::is_some), "{rows:?}");

    f.h.file("offline", "");
    f.h.file("out/agy", "");
    let events = refresh(&mut r, Trigger::Manual, &mut rows);
    for (i, v) in [Vendor::Claude, Vendor::Antigravity].into_iter().enumerate() {
        assert!(matches!(result_of(&events, v), Err(ProbeError::Failed(_))));
        assert_eq!(rows[i].last_good, good[i]);
    }
    let line = error_line(&rows[0]).unwrap();
    assert!(line.starts_with("Could not read Claude. Last read "), "{line}");

    fs::remove_file(f.h.path().join("offline")).unwrap();
    refresh(&mut r, Trigger::Manual, &mut rows);
    assert_eq!(rows[0].error, None);
}
