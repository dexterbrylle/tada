use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::detect::{self, Installed};
use crate::model::{Activity, ProbeError, Quota, Reading, Row, Vendor};
use crate::probe::{self, ProbeEnv};
use crate::vendors::{antigravity, claude, codex, deepseek, moonshot};

pub enum Trigger {
    Launch,
    Timer,
    MenuOpened,
    Manual,
    Wake,
}

fn age(last_finished: Option<SystemTime>, now: SystemTime) -> Option<Duration> {
    let last = last_finished?;
    Some(now.duration_since(last).unwrap_or(Duration::ZERO))
}

pub fn should_refresh(
    t: Trigger,
    running: bool,
    last_finished: Option<SystemTime>,
    now: SystemTime,
) -> bool {
    if running {
        return false;
    }
    match t {
        Trigger::Launch | Trigger::Timer | Trigger::Manual => true,
        Trigger::MenuOpened => match age(last_finished, now) {
            Some(age) => age > Duration::from_secs(60),
            None => true,
        },
        Trigger::Wake => match age(last_finished, now) {
            Some(age) => age > Duration::from_secs(15 * 60),
            None => true,
        },
    }
}

pub enum Event {
    Detected(Vec<Vendor>),
    /// The command line tool found for each vendor that has one.
    Programs(Vec<(Vendor, PathBuf)>),
    Started(Vendor),
    Finished(Vendor, Result<Reading, ProbeError>),
    /// Sessions in the last 24 hours, read after a vendor's quota. Only sent
    /// when the count could be read.
    Activity(Vendor, Activity),
    Done(SystemTime),
}

pub struct Refresher {
    home: PathBuf,
    search: Vec<PathBuf>,
    shell: Option<fn(&str) -> Option<PathBuf>>,
    detected: Option<Vec<Installed>>,
    claude_paused: Option<String>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Refresher {
    pub fn new(home: PathBuf) -> Self {
        let search = detect::search_dirs(&home);
        Self {
            home,
            search,
            shell: Some(detect::shell_lookup),
            detected: None,
            claude_paused: None,
        }
    }

    pub fn with_search(home: PathBuf, search: Vec<PathBuf>) -> Self {
        Self {
            home,
            search,
            shell: None,
            detected: None,
            claude_paused: None,
        }
    }

    pub fn run_once(&mut self, trigger: Trigger, emit: &mut dyn FnMut(Event)) {
        let redetect = self.detected.is_none() || matches!(trigger, Trigger::Manual);
        let installed = self.detected.get_or_insert_default();
        if redetect {
            let shell = self.shell.unwrap_or(|_| None);
            let mut current = detect::detect_cli(&self.home, &self.search, &shell);
            // Keep the prior Pi rows until a complete auth file says otherwise.
            current.extend(installed.drain(..).filter(|item| item.vendor.is_prepaid()));
            *installed = current;
        }
        let pi_changed = detect::recheck_pi(&self.home, installed);
        if redetect || pi_changed {
            emit(Event::Detected(
                installed.iter().map(|item| item.vendor).collect(),
            ));
        }
        if redetect {
            emit(Event::Programs(
                installed
                    .iter()
                    .filter_map(|item| Some((item.vendor, item.program.clone()?)))
                    .collect(),
            ));
        }

        let env = ProbeEnv {
            home: self.home.clone(),
            work_dir: self.home.join("Library/Application Support/Tada/work"),
        };
        for item in installed.iter() {
            emit(Event::Started(item.vendor));
            if item.vendor == Vendor::Claude {
                if let Some(message) = &self.claude_paused {
                    emit(Event::Finished(
                        Vendor::Claude,
                        Err(ProbeError::NotFree(message.clone())),
                    ));
                    continue;
                }
            }
            let (result, output) = match probe_vendor(item, &env) {
                Ok((reading, output)) => (Ok(reading), Some(output)),
                Err(error) => (Err(error), None),
            };
            if item.vendor == Vendor::Claude {
                if let Err(ProbeError::NotFree(message)) = &result {
                    self.claude_paused = Some(message.clone());
                }
            }
            emit(Event::Finished(item.vendor, result));
            // Only after a good quota read, and never at its expense.
            if let Some(activity) = output.and_then(|output| read_activity(item, &env, &output)) {
                emit(Event::Activity(item.vendor, activity));
            }
        }
        emit(Event::Done(SystemTime::now()));
    }
}

fn not_supported(vendor: Vendor) -> ProbeError {
    ProbeError::Failed(format!("{} is not supported", vendor.name()))
}

/// Claude's count is in the quota reply. Codex and Antigravity each take one
/// more short run of their own tool; any failure there just means no count.
fn read_activity(item: &Installed, env: &ProbeEnv, quota_output: &[u8]) -> Option<Activity> {
    match item.vendor {
        Vendor::Claude => claude::activity(quota_output),
        Vendor::Codex => {
            let spec = codex::activity_spec(item.program.as_deref()?, env);
            let output = probe::run_capped(&spec, codex::ACTIVITY_CAP).ok()?;
            codex::parse_activity(&output, now_unix())
        }
        Vendor::Antigravity => {
            let spec = antigravity::activity_spec(item.program.as_deref()?, env);
            let output = probe::run_capped(&spec, antigravity::ACTIVITY_CAP).ok()?;
            antigravity::parse_activity(&output, now_unix())
        }
        _ => None,
    }
}

fn probe_vendor(item: &Installed, env: &ProbeEnv) -> Result<(Reading, Vec<u8>), ProbeError> {
    let program = || {
        item.program
            .as_deref()
            .ok_or_else(|| ProbeError::Failed(format!("{} is not installed", item.vendor.name())))
    };
    let spec = match item.vendor {
        Vendor::Claude => claude::spec(program()?, env),
        Vendor::Codex => codex::spec(program()?, env),
        Vendor::Antigravity => antigravity::spec(program()?, env),
        Vendor::DeepSeek => deepseek::spec(&env.home, env)?,
        Vendor::Moonshot => moonshot::spec(&env.home, env)?,
        Vendor::OpenCode | Vendor::Omp | Vendor::Kimi => return Err(not_supported(item.vendor)),
    };
    let bytes = probe::run(&spec)?;
    let quota = match item.vendor {
        Vendor::Claude => claude::parse(&bytes, now_unix())?,
        Vendor::Codex => codex::parse(&bytes)?,
        Vendor::Antigravity => antigravity::parse(&bytes)?,
        Vendor::DeepSeek => deepseek::parse(&bytes)?,
        Vendor::Moonshot => moonshot::parse(&bytes)?,
        Vendor::OpenCode | Vendor::Omp | Vendor::Kimi => unreachable!("refused above"),
    };
    let read_at = match item.vendor {
        // A saved fetch time only dates a plan reading. An API key has no plan
        // limits to date, and its saved time may be left over from an old plan.
        Vendor::Claude if !matches!(quota, Quota::NoPlanLimits) => {
            UNIX_EPOCH + Duration::from_secs(claude::read_at(&env.home, now_unix())? as u64)
        }
        _ => SystemTime::now(),
    };
    Ok((Reading { quota, read_at }, bytes))
}

pub fn apply(rows: &mut Vec<Row>, event: &Event) {
    match event {
        Event::Detected(vendors) => {
            let mut next = Vec::with_capacity(vendors.len());
            for vendor in Vendor::ALL {
                if !vendors.contains(&vendor) {
                    continue;
                }
                match rows.iter().position(|row| row.vendor == vendor) {
                    Some(index) => next.push(rows.swap_remove(index)),
                    None => next.push(Row {
                        vendor,
                        last_good: None,
                        error: None,
                    }),
                }
            }
            *rows = next;
        }
        Event::Started(_) | Event::Programs(_) | Event::Activity(..) | Event::Done(_) => {}
        Event::Finished(vendor, result) => {
            if let Some(row) = rows.iter_mut().find(|row| row.vendor == *vendor) {
                match result {
                    Ok(reading) => {
                        row.last_good = Some(reading.clone());
                        row.error = None;
                    }
                    Err(error) => row.error = Some(error.clone()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Label, Pool, Quota, Reset, Window};

    fn time(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn triggers_decide_from_the_age_of_the_last_refresh() {
        let now = time(1_800_000_000);
        assert!(should_refresh(Trigger::Launch, false, Some(now), now));
        assert!(should_refresh(Trigger::Timer, false, Some(now), now));
        assert!(should_refresh(Trigger::Manual, false, Some(now), now));

        // A menu opens only for data over 60 seconds old.
        assert!(!should_refresh(
            Trigger::MenuOpened,
            false,
            Some(now - Duration::from_secs(60)),
            now
        ));
        assert!(should_refresh(
            Trigger::MenuOpened,
            false,
            Some(now - Duration::from_secs(61)),
            now
        ));
        assert!(should_refresh(Trigger::MenuOpened, false, None, now));

        // Waking refreshes only for data over 15 minutes old.
        assert!(!should_refresh(
            Trigger::Wake,
            false,
            Some(now - Duration::from_secs(15 * 60)),
            now
        ));
        assert!(should_refresh(
            Trigger::Wake,
            false,
            Some(now - Duration::from_secs(15 * 60 + 1)),
            now
        ));
        assert!(should_refresh(Trigger::Wake, false, None, now));

        // Never start a second refresh.
        assert!(!should_refresh(Trigger::Manual, true, None, now));
    }

    fn sample_reading(pct: u8) -> Reading {
        Reading {
            quota: Quota::Pools {
                pools: vec![Pool {
                    name: None,
                    windows: vec![Window {
                        label: Label::FiveHour,
                        left_pct: pct,
                        resets: Reset::Unknown,
                        in_icon: true,
                    }],
                }],
                reset_credit: None,
                extra_credits: None,
            },
            read_at: SystemTime::now(),
        }
    }

    #[test]
    fn detected_keeps_readings_and_follows_the_vendor_order() {
        let good = sample_reading(50);
        let mut rows = vec![
            Row {
                vendor: Vendor::Codex,
                last_good: Some(good.clone()),
                error: Some(ProbeError::Failed("old".into())),
            },
            Row {
                vendor: Vendor::DeepSeek,
                last_good: Some(sample_reading(1)),
                error: None,
            },
        ];
        apply(
            &mut rows,
            &Event::Detected(vec![Vendor::Codex, Vendor::Claude, Vendor::Antigravity]),
        );
        let vendors: Vec<Vendor> = rows.iter().map(|row| row.vendor).collect();
        assert_eq!(
            vendors,
            vec![Vendor::Claude, Vendor::Codex, Vendor::Antigravity]
        );
        assert_eq!(rows[0].last_good, None);
        assert_eq!(rows[0].error, None);
        assert_eq!(rows[1].last_good, Some(good));
        assert_eq!(rows[1].error, Some(ProbeError::Failed("old".into())));
    }

    #[test]
    fn a_failed_refresh_keeps_the_last_good_reading() {
        let good = sample_reading(70);
        let mut rows = vec![Row {
            vendor: Vendor::Claude,
            last_good: Some(good.clone()),
            error: None,
        }];

        apply(
            &mut rows,
            &Event::Finished(Vendor::Claude, Err(ProbeError::Failed("no reply".into()))),
        );
        assert_eq!(rows[0].last_good, Some(good.clone()));
        assert_eq!(rows[0].error, Some(ProbeError::Failed("no reply".into())));

        let fresh = sample_reading(80);
        apply(
            &mut rows,
            &Event::Finished(Vendor::Claude, Ok(fresh.clone())),
        );
        assert_eq!(rows[0].last_good, Some(fresh));
        assert_eq!(rows[0].error, None);
    }

    #[test]
    fn one_refresh_runs_the_probes_in_order_and_reports_each_one() {
        let home = std::env::temp_dir().join(format!(
            "ai-quota-refresh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let fixture = PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/claude.json"
        ));
        let script = home.join(".local/bin/claude");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf 'spawn\\n' >> \"$HOME/spawns\"\ncat '{}'\n",
                fixture.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mut refresher = Refresher::with_search(home.clone(), vec![home.join(".local/bin")]);
        let mut rows: Vec<Row> = Vec::new();
        let mut seen_detected: Option<Vec<Vendor>> = None;
        let mut finished: Vec<Vendor> = Vec::new();
        let mut done = false;
        refresher.run_once(Trigger::Launch, &mut |event| {
            match &event {
                Event::Detected(vendors) => seen_detected = Some(vendors.clone()),
                Event::Finished(vendor, result) => {
                    assert!(result.is_ok(), "{result:?}");
                    finished.push(*vendor);
                }
                Event::Done(_) => done = true,
                Event::Started(_) | Event::Programs(_) | Event::Activity(..) => {}
            }
            apply(&mut rows, &event);
        });
        assert_eq!(seen_detected, Some(vec![Vendor::Claude]));
        assert_eq!(finished, vec![Vendor::Claude]);
        assert!(done);
        assert_eq!(rows.len(), 1);
        match &rows[0].last_good.as_ref().unwrap().quota {
            Quota::Pools { pools, .. } => {
                assert_eq!(pools[0].windows.len(), 2);
                assert_eq!(pools[0].windows[0].label, Label::FiveHour);
                assert_eq!(pools[0].windows[0].left_pct, 84);
                assert_eq!(pools[0].windows[1].left_pct, 97);
            }
            other => panic!("expected pools, got {other:?}"),
        }
        let spawns = std::fs::read_to_string(home.join("spawns")).unwrap();
        assert_eq!(spawns.lines().count(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn claude_is_not_run_again_after_a_paid_read() {
        let home = std::env::temp_dir().join(format!(
            "ai-quota-refresh-pause-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let script = home.join(".local/bin/claude");
        let write_script = |fixture: &str| {
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\nprintf 'spawn\\n' >> \"$HOME/spawns\"\ncat '{}/tests/fixtures/{}'\n",
                    env!("CARGO_MANIFEST_DIR"),
                    fixture
                ),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write_script("claude.json");

        let mut refresher = Refresher::with_search(home.clone(), vec![home.join(".local/bin")]);
        let mut rows: Vec<Row> = Vec::new();
        let mut errors: Vec<ProbeError> = Vec::new();
        let run = |refresher: &mut Refresher, rows: &mut Vec<Row>, errors: &mut Vec<ProbeError>| {
            refresher.run_once(Trigger::Timer, &mut |event| {
                if let Event::Finished(_, Err(error)) = &event {
                    errors.push(error.clone());
                }
                apply(rows, &event);
            });
        };
        run(&mut refresher, &mut rows, &mut errors);
        assert_eq!(errors.len(), 0);
        let good = rows[0].last_good.clone().expect("the first read is kept");

        write_script("claude-not-free.json");
        run(&mut refresher, &mut rows, &mut errors);
        run(&mut refresher, &mut rows, &mut errors);

        let spawns = std::fs::read_to_string(home.join("spawns")).unwrap();
        assert_eq!(
            spawns.lines().count(),
            2,
            "the third refresh must not spawn"
        );
        assert_eq!(errors.len(), 2);
        for error in &errors {
            assert_eq!(error, &ProbeError::NotFree(claude::NOT_FREE.to_string()));
        }
        assert_eq!(rows[0].error, Some(errors[1].clone()));
        assert_eq!(rows[0].last_good, Some(good));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_api_key_with_a_stale_saved_time_still_reads() {
        let home = std::env::temp_dir().join(format!(
            "ai-quota-refresh-api-key-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let script = home.join(".local/bin/claude");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat '{}/tests/fixtures/claude-api-key.json'\n",
                env!("CARGO_MANIFEST_DIR")
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // A plan reading saved an hour ago must not fail a key with no limits.
        std::fs::write(
            home.join(".claude.json"),
            format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{}}}}}"#,
                (now_unix() - 60 * 60) * 1000
            ),
        )
        .unwrap();

        let mut refresher = Refresher::with_search(home.clone(), vec![home.join(".local/bin")]);
        let mut rows: Vec<Row> = Vec::new();
        refresher.run_once(Trigger::Timer, &mut |event| apply(&mut rows, &event));
        assert_eq!(rows[0].error, None);
        let good = rows[0].last_good.clone().expect("the read is kept");
        assert_eq!(good.quota, Quota::NoPlanLimits);
        let age = SystemTime::now()
            .duration_since(good.read_at)
            .expect("the read time is now");
        assert!(age < Duration::from_secs(5), "read_at is {age:?} old");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_stale_saved_time_fails_but_the_last_good_reading_stays() {
        let home = std::env::temp_dir().join(format!(
            "ai-quota-refresh-stale-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let script = home.join(".local/bin/claude");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat '{}/tests/fixtures/claude.json'\n",
                env!("CARGO_MANIFEST_DIR")
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let save_fetched = |secs: i64| {
            std::fs::write(
                home.join(".claude.json"),
                format!(
                    r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{}}}}}"#,
                    secs * 1000
                ),
            )
            .unwrap();
        };

        let mut refresher = Refresher::with_search(home.clone(), vec![home.join(".local/bin")]);
        let mut rows: Vec<Row> = Vec::new();
        let fetched = now_unix() - 60;
        save_fetched(fetched);
        refresher.run_once(Trigger::Timer, &mut |event| apply(&mut rows, &event));
        let good = rows[0].last_good.clone().expect("the first read is kept");
        assert_eq!(good.read_at, time(fetched as u64));
        assert_eq!(rows[0].error, None);

        save_fetched(now_unix() - 20 * 60);
        refresher.run_once(Trigger::Timer, &mut |event| apply(&mut rows, &event));
        assert_eq!(
            rows[0].error,
            Some(ProbeError::Failed("Claude repeated an old reading".into()))
        );
        assert_eq!(rows[0].last_good, Some(good));
        let _ = std::fs::remove_dir_all(&home);
    }
}
