use std::cell::OnceCell;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use libc::{kill, SIGKILL};

use crate::model::ProbeError;

pub struct ProbeEnv {
    pub home: PathBuf,
    pub work_dir: PathBuf,
}

pub enum ProbeInput {
    Null,
    Bytes(Vec<u8>),
    /// A line-oriented request. `done` sees new output starting at the
    /// previous unfinished line, including a possibly unterminated reply.
    Interactive {
        bytes: Vec<u8>,
        done: fn(&[u8]) -> bool,
    },
}

pub struct ProbeSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub work_dir: PathBuf,
    pub input: ProbeInput,
    pub timeout: Duration,
}

pub const TIMEOUT: Duration = Duration::from_secs(20);
pub const OUTPUT_CAP: usize = 256 * 1024;

/// How long to wait for stdout to close once the child is gone. A grandchild
/// that escaped the process group can hold the pipe open; the read must not
/// keep the refresh waiting.
const READ_GRACE: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Shared {
    out: Vec<u8>,
    eof: bool,
    capped: bool,
    done_seen: bool,
    stop_writer: bool,
    exit: Option<Option<ExitStatus>>,
}

fn kill_group(pid: u32) {
    // Negative pid addresses the whole group created by process_group(0).
    unsafe {
        kill(-(pid as i32), SIGKILL);
    }
}

static PROCESS_TERMINATING: AtomicBool = AtomicBool::new(false);

// Called by the SIGTERM handler as well as the menu action.
pub(crate) fn request_process_termination() {
    PROCESS_TERMINATING.store(true, Ordering::SeqCst);
}

#[derive(Default)]
pub(crate) struct Cancellation {
    requested: AtomicBool,
    groups: Mutex<Vec<u32>>,
    reaped: Condvar,
}

thread_local! {
    static CANCELLATION: OnceCell<Arc<Cancellation>> = const { OnceCell::new() };
}

impl Cancellation {
    pub(crate) fn install(self: &Arc<Self>) {
        CANCELLATION.with(|slot| assert!(slot.set(self.clone()).is_ok()));
    }

    pub(crate) fn current() -> Option<Arc<Self>> {
        CANCELLATION.with(|slot| slot.get().cloned())
    }

    pub(crate) fn request(&self) {
        self.requested.store(true, Ordering::SeqCst);
    }

    pub(crate) fn requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst) || PROCESS_TERMINATING.load(Ordering::SeqCst)
    }

    fn remove(&self, group: u32) {
        let mut active = self.groups.lock().unwrap();
        active.retain(|&active_group| active_group != group);
        if active.is_empty() {
            self.reaped.notify_all();
        }
    }

    pub(crate) fn cancel(&self) {
        self.request();
        // Any spawn in progress publishes its group before unlocking.
        // Others will see the request and skip spawn.
        let mut active = self.groups.lock().unwrap();
        while !active.is_empty() {
            for &group in active.iter() {
                kill_group(group);
            }
            active = self.reaped.wait(active).unwrap();
        }
    }
}

fn target_dirs(program: &Path) -> Option<Vec<PathBuf>> {
    // Validate the whole chain before adding any directories.
    let canonical = std::fs::canonicalize(program).ok()?;
    let mut current = program.to_path_buf();
    let mut dirs = Vec::new();
    for _ in 0..64 {
        match std::fs::read_link(&current) {
            Ok(target) => {
                current = current.parent()?.join(target);
                dirs.push(current.parent()?.canonicalize().ok()?);
            }
            Err(error) if error.kind() == ErrorKind::InvalidInput => {
                dirs.push(canonical.parent()?.to_path_buf());
                return Some(dirs);
            }
            Err(_) => return None,
        }
    }
    None
}

fn base_env(home: &OsStr, program: &Path) -> Vec<(OsString, OsString)> {
    let home_path = PathBuf::from(home);
    let user = std::env::var_os("USER")
        .filter(|value| !value.is_empty())
        .or_else(|| home_path.file_name().map(|name| name.to_os_string()))
        .unwrap_or_else(|| OsString::from("user"));

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = program.parent() {
        dirs.push(parent.to_path_buf());
    }
    dirs.push(home_path.join(".local/bin"));
    for dir in [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ] {
        dirs.push(PathBuf::from(dir));
    }
    for parent in target_dirs(program).into_iter().flatten() {
        if !dirs
            .iter()
            .any(|dir| std::fs::canonicalize(dir).is_ok_and(|dir| dir == parent))
        {
            dirs.push(parent);
        }
    }
    // A colon in a legitimate folder name would silently add a second
    // search location. Keep only representable absolute PATH entries.
    let path =
        std::env::join_paths(dirs.iter().filter(|dir| {
            dir.is_absolute() && !dir.as_os_str().as_encoded_bytes().contains(&b':')
        }))
        .expect("PATH components contain no separator");

    vec![
        (OsString::from("HOME"), home.to_os_string()),
        (OsString::from("USER"), user.clone()),
        (OsString::from("LOGNAME"), user),
        (
            OsString::from("TMPDIR"),
            std::env::temp_dir().into_os_string(),
        ),
        (OsString::from("LANG"), OsString::from("en_US.UTF-8")),
        (OsString::from("PATH"), path),
    ]
}

fn exit_description(status: &ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit status {code}"),
        None => "a signal".to_string(),
    }
}

fn spawn_writer(
    mut stdin: ChildStdin,
    bytes: Vec<u8>,
    keep_open: bool,
    shared: Arc<(Mutex<Shared>, Condvar)>,
) {
    thread::spawn(move || {
        // A child that exits early closes the pipe; the write error is the
        // child's business, not a probe failure by itself.
        let _ = stdin.write_all(&bytes);
        let _ = stdin.flush();
        if keep_open {
            let (lock, ready) = &*shared;
            let mut state = lock.lock().unwrap();
            while !state.stop_writer {
                state = ready.wait(state).unwrap();
            }
        }
        drop(stdin);
    });
}

fn spawn_reader(
    mut stdout: impl Read + Send + 'static,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    done: Option<fn(&[u8]) -> bool>,
    cap: usize,
) {
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        let mut line_start = 0;
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let capped = {
                        let mut state = shared.0.lock().unwrap();
                        let start = state.out.len();
                        if start + n > cap {
                            state.capped = true;
                        } else {
                            state.out.extend_from_slice(&chunk[..n]);
                            if let Some(check) = done.filter(|_| !state.done_seen) {
                                state.done_seen = check(&state.out[line_start..]);
                                if let Some(end) = chunk[..n].iter().rposition(|&b| b == b'\n') {
                                    line_start = start + end + 1;
                                }
                            }
                        }
                        if state.done_seen || state.capped {
                            shared.1.notify_all();
                        }
                        state.capped
                    };
                    if capped {
                        break;
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let mut state = shared.0.lock().unwrap();
        state.eof = true;
        shared.1.notify_all();
    });
}

pub fn run(spec: &ProbeSpec) -> Result<Vec<u8>, ProbeError> {
    run_capped(spec, OUTPUT_CAP)
}

/// [`run`] with another limit on the output, for a reply known to be larger
/// than a quota reading.
pub fn run_capped(spec: &ProbeSpec, cap: usize) -> Result<Vec<u8>, ProbeError> {
    let cancellation = Cancellation::current();
    let cancelled = || cancellation.as_ref().is_some_and(|token| token.requested());
    let cancelled_error = || ProbeError::Failed("Probe cancelled".into());
    if cancelled() {
        return Err(cancelled_error());
    }

    let name = spec
        .program
        .file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_else(|| spec.program.display().to_string());

    if let Err(error) = std::fs::create_dir_all(&spec.work_dir) {
        return Err(ProbeError::Failed(format!(
            "{name}: working folder is unavailable: {error}"
        )));
    }

    let home = spec
        .env
        .iter()
        .find(|(key, _)| key == "HOME")
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var_os("HOME"))
        .unwrap_or_else(|| OsString::from("/"));

    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.work_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear()
        .process_group(0);
    match &spec.input {
        ProbeInput::Null => {
            command.stdin(Stdio::null());
        }
        ProbeInput::Bytes(_) | ProbeInput::Interactive { .. } => {
            command.stdin(Stdio::piped());
        }
    }
    for (key, value) in base_env(&home, &spec.program) {
        command.env(key, value);
    }
    for (key, value) in &spec.env {
        command.env(key, value);
    }

    let mut active = cancellation
        .as_ref()
        .map(|token| token.groups.lock().unwrap());
    if cancelled() {
        return Err(cancelled_error());
    }
    let mut child = command
        .spawn()
        .map_err(|_| ProbeError::Failed(format!("{name}: could not start")))?;
    let group = child.id();
    if let Some(active) = &mut active {
        active.push(group);
    }
    if cancelled() {
        kill_group(group);
    }
    drop(active);

    let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));

    if let Some(stdin) = child.stdin.take() {
        let (bytes, keep_open) = match &spec.input {
            ProbeInput::Bytes(bytes) => (bytes.clone(), false),
            ProbeInput::Interactive { bytes, .. } => (bytes.clone(), true),
            ProbeInput::Null => (Vec::new(), false),
        };
        spawn_writer(stdin, bytes, keep_open, Arc::clone(&shared));
    }

    let done = match &spec.input {
        ProbeInput::Interactive { done, .. } => Some(*done),
        _ => None,
    };
    if let Some(stdout) = child.stdout.take() {
        spawn_reader(stdout, Arc::clone(&shared), done, cap);
    }

    let waiter_shared = Arc::clone(&shared);
    let waiter_cancellation = cancellation.clone();
    thread::spawn(move || {
        let status = child.wait().ok();
        kill_group(group);
        if let Some(token) = &waiter_cancellation {
            token.remove(group);
        }
        let mut state = waiter_shared.0.lock().unwrap();
        state.exit = Some(status);
        waiter_shared.1.notify_all();
    });

    let timeout_at = Instant::now() + spec.timeout;
    let abandon_at = timeout_at + Duration::from_secs(2);
    let mut timed_out = false;
    let mut abandoned = false;
    let mut killed = false;
    let status = {
        let (lock, ready) = &*shared;
        let mut state = lock.lock().unwrap();
        loop {
            if let Some(status) = state.exit {
                break status;
            }
            if !killed && (state.done_seen || state.capped || cancelled()) {
                killed = true;
                kill_group(group);
            }
            let now = Instant::now();
            if !timed_out && now >= timeout_at {
                timed_out = true;
                killed = true;
                kill_group(group);
            }
            if !cancelled() && now >= abandon_at {
                abandoned = true;
                break None;
            }
            state = if cancelled() {
                ready.wait(state).unwrap()
            } else {
                let deadline = if timed_out { abandon_at } else { timeout_at };
                let (guard, _) = ready
                    .wait_timeout(state, deadline.saturating_duration_since(now))
                    .unwrap();
                guard
            };
        }
    };

    // Whatever happened, nothing from this probe may outlive it.
    if abandoned {
        kill_group(group);
        if let Some(token) = &cancellation {
            token.remove(group);
        }
    }

    let (out, capped, done_seen) = {
        let (lock, ready) = &*shared;
        let mut state = lock.lock().unwrap();
        state.stop_writer = true;
        ready.notify_all();
        if cancelled() {
            return Err(cancelled_error());
        }
        let deadline = Instant::now() + READ_GRACE;
        while !state.eof && !state.capped {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = ready.wait_timeout(state, deadline - now).unwrap();
            state = guard;
        }
        (
            std::mem::take(&mut state.out),
            state.capped,
            state.done_seen,
        )
    };

    if timed_out {
        return Err(ProbeError::Failed(format!(
            "{name}: no reply within {} seconds",
            spec.timeout.as_secs()
        )));
    }
    if capped {
        return Err(ProbeError::Failed(format!(
            "{name}: output over the {} KB cap",
            cap / 1024
        )));
    }
    match status {
        Some(status) if status.success() => Ok(out),
        Some(_status) if done_seen || !out.is_empty() => Ok(out),
        Some(status) => Err(ProbeError::Failed(format!(
            "{name}: {}",
            exit_description(&status)
        ))),
        None => Err(ProbeError::Failed(format!("{name}: did not finish"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ai-quota-probe-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_spec(program: &str, args: &[&str], input: ProbeInput, dir: &Path) -> ProbeSpec {
        ProbeSpec {
            program: PathBuf::from(program),
            args: args.iter().map(OsString::from).collect(),
            env: vec![(OsString::from("HOME"), dir.as_os_str().to_os_string())],
            work_dir: dir.join("work"),
            input,
            timeout: Duration::from_secs(5),
        }
    }

    fn original_path(home: &Path, bin: &Path) -> String {
        format!(
            "{}:{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
            bin.display(),
            home.join(".local/bin").display()
        )
    }

    #[test]
    fn a_symlinked_program_finds_a_helper_beside_its_target() {
        let home = temp_dir("symlink-runtime");
        let bin = home.join("bin");
        let runtime_bin = home.join("runtime/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&runtime_bin).unwrap();

        let target = runtime_bin.join("wrapper");
        let helper = runtime_bin.join("fake-runtime");
        std::fs::write(&target, "#!/usr/bin/env fake-runtime\n").unwrap();
        std::fs::write(&helper, "#!/bin/sh\nprintf 'runtime ran\\n%s' \"$PATH\"\n").unwrap();
        for program in [&target, &helper] {
            std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let wrapper = bin.join("wrapper");
        symlink(&target, &wrapper).unwrap();

        let spec = make_spec(wrapper.to_str().unwrap(), &[], ProbeInput::Null, &home);
        let expected = format!(
            "runtime ran\n{}:{}",
            original_path(&home, &bin),
            runtime_bin.canonicalize().unwrap().display()
        );
        assert_eq!(run(&spec).unwrap(), expected.as_bytes());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_chain_of_links_finds_a_helper_beside_a_middle_link() {
        let home = temp_dir("symlink-chain");
        let bin = home.join("bin");
        let version_bin = home.join(".nvm/versions/node/v22.x/bin");
        let package_bin = version_bin.join("../lib/node_modules/tool/bin");
        for dir in [&bin, &version_bin, &package_bin] {
            std::fs::create_dir_all(dir).unwrap();
        }

        let script = package_bin.join("tool.js");
        let helper = version_bin.join("fake-runtime");
        std::fs::write(&script, "#!/usr/bin/env fake-runtime\n").unwrap();
        std::fs::write(&helper, "#!/bin/sh\nprintf 'runtime ran\\n%s' \"$PATH\"\n").unwrap();
        for program in [&script, &helper] {
            std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        symlink(
            "../lib/node_modules/tool/bin/tool.js",
            version_bin.join("tool"),
        )
        .unwrap();
        let wrapper = bin.join("tool");
        symlink(version_bin.join("tool"), &wrapper).unwrap();

        let spec = make_spec(wrapper.to_str().unwrap(), &[], ProbeInput::Null, &home);
        let expected = format!(
            "runtime ran\n{}:{}:{}",
            original_path(&home, &bin),
            version_bin.canonicalize().unwrap().display(),
            package_bin.canonicalize().unwrap().display()
        );
        assert_eq!(run(&spec).unwrap(), expected.as_bytes());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn broken_and_cyclic_chains_keep_the_exact_path() {
        let home = temp_dir("invalid-symlink-chain");
        let bin = home.join("bin");
        let middle = home.join("middle");
        for dir in [&bin, &middle] {
            std::fs::create_dir_all(dir).unwrap();
        }
        symlink(middle.join("broken"), bin.join("broken")).unwrap();
        symlink("missing", middle.join("broken")).unwrap();
        symlink(middle.join("cycle"), bin.join("cycle")).unwrap();
        symlink("../bin/cycle", middle.join("cycle")).unwrap();

        let expected = original_path(&home, &bin);
        for name in ["broken", "cycle"] {
            let (_, path) = base_env(home.as_os_str(), &bin.join(name))
                .into_iter()
                .find(|(key, _)| key == "PATH")
                .unwrap();
            assert_eq!(path, expected.as_str());
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn path_components_cannot_insert_extra_search_folders() {
        let env = base_env(OsStr::new("/home:name"), Path::new("/bin:./injected/tool"));
        let (_, path) = env.iter().find(|(key, _)| key == "PATH").unwrap();
        assert_eq!(
            path,
            "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        );
    }

    #[test]
    fn a_plain_program_keeps_the_exact_path() {
        let dir = temp_dir("plain-path");
        let home = dir.join("home");
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();

        let target = home.join(".local/bin/wrapper");
        std::fs::write(bin.join("plain"), "#!/bin/sh\n").unwrap();
        std::fs::write(&target, "#!/bin/sh\n").unwrap();
        symlink(&target, bin.join("linked")).unwrap();

        let canonical_home = home.canonicalize().unwrap();
        let alias = if let Ok(suffix) = canonical_home.strip_prefix("/private/var") {
            Path::new("/var").join(suffix)
        } else {
            // Also exercise a directory alias when TMPDIR is outside /var.
            let alias = dir.join("alias");
            symlink(&canonical_home, &alias).unwrap();
            alias
        };
        for home in [canonical_home, alias] {
            let bin = home.join("bin");
            let expected = original_path(&home, &bin);
            for name in ["plain", "linked", "missing"] {
                let (_, path) = base_env(home.as_os_str(), &bin.join(name))
                    .into_iter()
                    .find(|(key, _)| key == "PATH")
                    .unwrap();
                assert_eq!(path, expected.as_str());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn returns_stdout_with_a_clean_environment() {
        let dir = temp_dir("env");
        let spec = make_spec(
            "/bin/sh",
            &["-c", "printf '%s|%s|%s' \"$HOME\" \"$LANG\" \"$INHERITED\""],
            ProbeInput::Null,
            &dir,
        );
        std::env::set_var("INHERITED", "leaked");
        let out = run(&spec).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert_eq!(text, format!("{}|en_US.UTF-8|", dir.display()));
        std::env::remove_var("INHERITED");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_stdin_bytes_then_closes() {
        let dir = temp_dir("bytes");
        let spec = make_spec("/bin/cat", &[], ProbeInput::Bytes(b"hello".to_vec()), &dir);
        assert_eq!(run(&spec).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interactive_checks_completed_lines_only_once_and_keeps_partial_lines() {
        use std::sync::atomic::AtomicUsize;
        static LINES: AtomicUsize = AtomicUsize::new(0);
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let mut output = b"ignored\n".repeat(1023);
        output.extend_from_slice(b"reply split across reads");
        spawn_reader(
            std::io::Cursor::new(output.clone()),
            shared.clone(),
            Some(|bytes| {
                LINES.fetch_add(
                    bytes.iter().filter(|&&b| b == b'\n').count(),
                    Ordering::Relaxed,
                );
                bytes.ends_with(b"reply split across reads")
            }),
            OUTPUT_CAP,
        );
        let state = shared
            .1
            .wait_while(shared.0.lock().unwrap(), |s| !s.eof)
            .unwrap();
        assert!(state.done_seen);
        assert_eq!(state.out, output);
        assert_eq!(LINES.load(Ordering::Relaxed), 1023);
    }

    #[test]
    fn interactive_stops_once_done() {
        let dir = temp_dir("interactive");
        let spec = make_spec(
            "/bin/cat",
            &[],
            ProbeInput::Interactive {
                bytes: b"ping".to_vec(),
                done: |out| out.len() >= 4,
            },
            &dir,
        );
        let start = Instant::now();
        let out = run(&spec).unwrap();
        assert_eq!(out, b"ping");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeout_is_a_failure_and_is_quick() {
        let dir = temp_dir("timeout");
        let mut spec = make_spec("/bin/sh", &["-c", "sleep 30"], ProbeInput::Null, &dir);
        spec.timeout = Duration::from_millis(300);
        let start = Instant::now();
        let result = run(&spec);
        assert!(matches!(result, Err(ProbeError::Failed(_))));
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_over_the_cap_fails() {
        let dir = temp_dir("cap");
        let mut spec = make_spec(
            "/bin/sh",
            &["-c", "head -c 400000 /dev/zero"],
            ProbeInput::Null,
            &dir,
        );
        spec.timeout = Duration::from_secs(10);
        let start = Instant::now();
        let result = run(&spec);
        assert!(matches!(result, Err(ProbeError::Failed(_))));
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nonzero_exit_keeps_stdout_for_the_parser() {
        let dir = temp_dir("exit");
        let spec = make_spec(
            "/bin/sh",
            &["-c", "printf x; exit 3"],
            ProbeInput::Null,
            &dir,
        );
        assert_eq!(run(&spec).unwrap(), b"x");

        let spec = make_spec("/bin/sh", &["-c", "exit 3"], ProbeInput::Null, &dir);
        assert!(matches!(run(&spec), Err(ProbeError::Failed(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_grandchild_cannot_hold_stdout_open() {
        let dir = temp_dir("grandchild");
        let mut spec = make_spec(
            "/bin/sh",
            &["-c", "sleep 10 & printf done"],
            ProbeInput::Null,
            &dir,
        );
        spec.timeout = Duration::from_secs(10);
        let start = Instant::now();
        let out = run(&spec).unwrap();
        assert_eq!(out, b"done");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn creates_the_working_folder() {
        let dir = temp_dir("cwd");
        let spec = make_spec("/bin/sh", &["-c", "pwd"], ProbeInput::Null, &dir);
        let out = run(&spec).unwrap();
        let text = String::from_utf8_lossy(&out);
        // /var is a symlink to /private/var on macOS, and the child prints the
        // physical path, so compare canonical paths rather than the spelling.
        assert_eq!(
            std::fs::canonicalize(text.trim()).unwrap(),
            std::fs::canonicalize(dir.join("work")).unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancellation_kills_the_active_group_and_prevents_another_spawn() {
        let dir = temp_dir("cancel");
        let cancellation = Arc::new(Cancellation::default());
        let worker_token = cancellation.clone();
        let worker_dir = dir.clone();
        let worker = thread::spawn(move || {
            worker_token.install();
            let spec = make_spec(
                "/bin/sh",
                &["-c", r#"sleep 30 & printf '%s %s' "$$" "$!" > pids; wait"#],
                ProbeInput::Null,
                &worker_dir,
            );
            let result = run(&spec);
            let next = make_spec(
                "/bin/sh",
                &["-c", "touch spawned"],
                ProbeInput::Null,
                &worker_dir,
            );
            (result, run(&next))
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let pids = loop {
            if let Ok(contents) = std::fs::read_to_string(dir.join("work/pids")) {
                let pids: Vec<i32> = contents
                    .split_whitespace()
                    .map(|pid| pid.parse().unwrap())
                    .collect();
                if pids.len() == 2 {
                    break pids;
                }
            }
            assert!(
                Instant::now() < deadline,
                "probe never published its process IDs"
            );
            thread::sleep(Duration::from_millis(5));
        };
        let start = Instant::now();
        cancellation.cancel();
        let cancelled = Err(ProbeError::Failed("Probe cancelled".into()));
        assert_eq!(worker.join().unwrap(), (cancelled.clone(), cancelled));
        assert!(start.elapsed() < Duration::from_millis(500));
        assert!(!dir.join("work/spawned").exists());
        // The direct child is reaped before cancel returns. A grandchild
        // can briefly remain as a zombie while launchd reaps it.
        assert_eq!(unsafe { kill(pids[0], 0) }, -1);
        let deadline = Instant::now() + Duration::from_secs(1);
        while unsafe { kill(pids[1], 0) } == 0 {
            assert!(
                Instant::now() < deadline,
                "grandchild survived cancellation"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancellation_before_spawn_leaves_the_working_directory_untouched() {
        let dir = temp_dir("cancel-before-spawn");
        let worker_dir = dir.clone();
        thread::spawn(move || {
            let cancellation = Arc::new(Cancellation::default());
            cancellation.install();
            cancellation.cancel();
            let spec = make_spec("/bin/echo", &["not started"], ProbeInput::Null, &worker_dir);
            assert_eq!(
                run(&spec),
                Err(ProbeError::Failed("Probe cancelled".into()))
            );
            assert!(!spec.work_dir.exists());
        })
        .join()
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_program_is_a_failure() {
        let dir = temp_dir("missing");
        let spec = make_spec("/nonexistent/program", &[], ProbeInput::Null, &dir);
        assert!(matches!(run(&spec), Err(ProbeError::Failed(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
