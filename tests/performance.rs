//! Offline release measurements. Run with
//! cargo test --locked --release --test performance -- --ignored --nocapture
mod common;

use ai_quota::refresh::{Event, Refresher, Trigger};
use common::TempHome;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn median(label: &str, home: &TempHome) {
    let mut r = Refresher::with_search(home.path().into(), vec![home.path().join("bin")]);
    let mut samples = Vec::new();
    for _ in 0..16 {
        let mut success = false;
        let start = Instant::now();
        r.run_once(Trigger::Manual, &mut |event| {
            if let Event::Finished(_, reading) = event {
                reading.unwrap();
                success = true;
            }
        });
        assert!(success);
        samples.push(start.elapsed());
    }
    let samples = &mut samples[1..];
    samples.sort_unstable();
    println!("{label}  {:?}", samples[samples.len() / 2]);
}

#[test]
#[ignore = "release timing with fake CLIs"]
fn offline_refresh() {
    let home = TempHome::new("bench-codex");
    home.file(".codex/auth.json", "{}");
    home.script("bin/codex", r#"exec /bin/cat "$HOME/out""#);
    let codex = include_str!("fixtures/codex.jsonl");
    home.file("out", codex);
    median("Codex fixture", &home);
    let notification = "{\"method\":\"skills/changed\",\"params\":{}}\n";
    let noisy = notification.repeat(6400) + codex;
    home.file("out", &noisy);
    let expected = ai_quota::vendors::codex::parse(codex.as_bytes()).unwrap();
    let mut samples = Vec::new();
    for _ in 0..51 {
        let start = Instant::now();
        let parsed =
            ai_quota::vendors::codex::parse(std::hint::black_box(noisy.as_bytes())).unwrap();
        samples.push(start.elapsed());
        assert_eq!(parsed, expected);
    }
    samples.sort_unstable();
    println!(
        "Codex parse only with 6400 notifications  {:?}",
        samples[25]
    );
    median("Codex with 6400 notifications", &home);

    let home = TempHome::new("bench-claude");
    home.dir(".claude");
    home.script("bin/claude", r#"exec /bin/cat "$HOME/out""#);
    home.file("out", include_str!("fixtures/claude.json"));
    median("Claude fixture", &home);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let padding = "x".repeat(4 * 1024 * 1024);
    home.file(
        ".claude.json",
        format!(r#"{{"other":"{padding}","cachedUsageUtilization":{{"fetchedAtMs":{now}}}}}"#),
    );
    median("Claude with 4 MiB state", &home);

    let home = TempHome::new("bench-pi");
    home.file(".pi/agent/auth.json", format!(
        r#"{{"other":"{padding}","deepseek":{{"key":"!disabled"}},"moonshotai":{{"key":"!disabled"}}}}"#
    ));
    let start = Instant::now();
    for _ in 0..15 {
        assert_eq!(
            ai_quota::detect::detect(home.path(), &[], &|_| None).len(),
            2
        );
    }
    println!(
        "Pi detection with 4 MiB state  {:?} mean",
        start.elapsed() / 15
    );
}
