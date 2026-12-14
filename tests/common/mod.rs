//! Shared helpers. Nothing here touches the real home, real CLIs or the network.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ai_quota::model::*;
use objc2_foundation::{NSDate, NSTimeZone};

pub mod shot;

/// A fresh folder under the temporary directory, removed on drop.
pub struct TempHome(PathBuf);

impl TempHome {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ai-quota-test-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst),
            name
        ));
        fs::create_dir_all(&dir).unwrap();
        TempHome(fs::canonicalize(dir).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn file(&self, rel: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, contents).unwrap();
        p
    }

    pub fn dir(&self, rel: &str) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// An executable `/bin/sh` script. Bodies use absolute command paths only.
    pub fn script(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.file(rel, format!("#!/bin/sh\n{body}\n"));
        chmod(&p, 0o755);
        p
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn chmod(p: &Path, mode: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

/// Waits for the process whose pid is in `pidfile` to disappear.
pub fn assert_process_dies(pidfile: &Path) {
    let pid = fs::read_to_string(pidfile).expect("the fake wrote no pid file");
    let pid = pid.trim();
    assert!(!pid.is_empty(), "empty pid file");
    let start = Instant::now();
    loop {
        let alive = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&alive.stdout);
        // Gone, or a zombie that only waits for its new parent to reap it.
        if state.trim().is_empty() || state.trim().starts_with('Z') {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "grandchild {pid} survived the probe"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Unix seconds of a UTC date and time.
pub fn utc(y: i64, m: i64, d: i64, h: i64, min: i64, s: i64) -> i64 {
    days_from_civil(y, m, d) * 86400 + h * 3600 + min * 60 + s
}

pub fn at(t: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(t as u64)
}

pub struct Local {
    pub day: i64,
    pub month: &'static str,
    pub weekday: &'static str,
    pub hhmm: String,
}

/// The local wall clock at `t`: Foundation gives the offset, arithmetic does the rest.
pub fn local(t: i64) -> Local {
    let date = NSDate::dateWithTimeIntervalSince1970(t as f64);
    let offset = NSTimeZone::localTimeZone().secondsFromGMTForDate(&date) as i64;
    let l = t + offset;
    let days = l.div_euclid(86400);
    let secs = l.rem_euclid(86400);
    let doe = (days + 719468).rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // 1 January 1970 was a Thursday.
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    Local {
        day,
        month: MONTHS[(month - 1) as usize],
        weekday: DAYS[days.rem_euclid(7) as usize],
        hhmm: format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60),
    }
}

/// The four vendors of phase 1, whose behaviour must not regress.
pub const FOUR: [Vendor; 4] = [
    Vendor::Claude,
    Vendor::Codex,
    Vendor::Antigravity,
    Vendor::DeepSeek,
];

pub fn window(label: Label, left_pct: u8, resets: Reset, in_icon: bool) -> Window {
    Window { label, left_pct, resets, in_icon }
}

pub fn pool(windows: Vec<Window>) -> Pool {
    Pool { name: None, windows }
}

pub fn pools(pools: Vec<Pool>) -> Quota {
    Quota::Pools {
        pools,
        reset_credit: None,
        extra_credits: None,
    }
}

/// A quota with one in-icon window at `pct`.
pub fn percent(pct: u8) -> Quota {
    pools(vec![pool(vec![window(Label::FiveHour, pct, Reset::Unknown, true)])])
}

pub fn balance(cents: u32, available: bool) -> Quota {
    Quota::Credits(Credits::prepaid_usd(cents, available))
}

pub fn row(vendor: Vendor, quota: Quota, read_at: i64) -> Row {
    Row {
        vendor,
        last_good: Some(Reading { quota, read_at: at(read_at) }),
        error: None,
    }
}

pub fn unread(vendor: Vendor) -> Row {
    Row { vendor, last_good: None, error: None }
}

pub fn assert_failed<T: std::fmt::Debug>(r: Result<T, ProbeError>) {
    assert!(matches!(r, Err(ProbeError::Failed(_))), "expected Failed, got {r:?}");
}
