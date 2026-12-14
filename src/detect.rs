use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::model::Vendor;
use crate::probe::{ProbeInput, ProbeSpec, TIMEOUT};
use crate::vendors::balance;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub vendor: Vendor,
    pub program: Option<PathBuf>,
}

pub fn search_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]
}

fn executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

fn find_program(search: &[PathBuf], name: &str) -> Option<PathBuf> {
    search
        .iter()
        .map(|dir| dir.join(name))
        .find(|candidate| executable_file(candidate))
}

/// Pi stores its credentials in `~/.pi/agent/auth.json`. Only the existence of
/// the provider's object matters here; the probe reads its key.
///
/// `None` when the file cannot be read or parsed, as while Pi is rewriting it.
fn pi_has_provider(home: &Path, provider: &str) -> Option<bool> {
    match std::fs::read(home.join(".pi/agent/auth.json")) {
        Ok(bytes) => balance::pi_entry(&bytes, provider)
            .ok()
            .map(|entry| entry.is_some_and(|entry| entry.is_object)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

const PI_VENDORS: [(Vendor, &str); 2] = [
    (Vendor::DeepSeek, "deepseek"),
    (Vendor::Moonshot, "moonshotai"),
];

/// Brings the vendors that live in Pi's auth file up to date and leaves the
/// rest alone. It costs one small file, where looking for a CLI can mean asking
/// the login shell. Returns whether the list changed.
pub fn recheck_pi(home: &Path, installed: &mut Vec<Installed>) -> bool {
    let mut changed = false;
    for (vendor, provider) in PI_VENDORS {
        let listed = installed.iter().any(|item| item.vendor == vendor);
        let Some(present) = pi_has_provider(home, provider) else {
            continue;
        };
        if present == listed {
            continue;
        }
        changed = true;
        if present {
            installed.push(Installed {
                vendor,
                program: None,
            });
        } else {
            installed.retain(|item| item.vendor != vendor);
        }
    }
    if changed {
        installed.sort_by_key(|item| Vendor::ALL.iter().position(|v| *v == item.vendor));
    }
    changed
}

pub fn detect(
    home: &Path,
    search: &[PathBuf],
    shell: &dyn Fn(&str) -> Option<PathBuf>,
) -> Vec<Installed> {
    let mut installed = Vec::new();

    for vendor in Vendor::ALL {
        let (name, marker) = match vendor {
            Vendor::Claude => ("claude", home.join(".claude")),
            Vendor::Codex => ("codex", home.join(".codex/auth.json")),
            Vendor::Antigravity => ("agy", home.join(".gemini/antigravity-cli")),
            // Found in Pi's auth file, below.
            Vendor::DeepSeek | Vendor::Moonshot => continue,
            // Not probed on this machine: they exist in the model only.
            Vendor::OpenCode | Vendor::Omp | Vendor::Kimi => continue,
        };

        // The setup marker comes first: a vendor that was never set up costs no
        // search and never reaches the login shell. The shell is asked at most
        // once for each program missing from the folders.
        if !marker.exists() {
            continue;
        }
        let found = find_program(search, name)
            .or_else(|| shell(name).filter(|path| path.is_absolute() && executable_file(path)));
        if let Some(program) = found {
            installed.push(Installed {
                vendor,
                program: Some(program),
            });
        }
    }
    recheck_pi(home, &mut installed);
    installed
}

const PATH_MARKER: &str = "AI_QUOTA_PATH:";

/// The only shells Tada will ever run. Anything else, including `/bin/sh` or a
/// relative name, falls back to `/bin/zsh`.
const LOGIN_SHELLS: [&str; 6] = [
    "/bin/zsh",
    "/bin/bash",
    "/opt/homebrew/bin/bash",
    "/usr/local/bin/bash",
    "/opt/homebrew/bin/fish",
    "/usr/local/bin/fish",
];

/// The shells to try, in order: the user's shell when it is one of the six and
/// is executable, then `/bin/zsh` once as the fallback. Pure, so tests never
/// have to touch the process environment.
fn login_shells(shell: Option<&OsStr>, executable: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let zsh = PathBuf::from("/bin/zsh");
    let user = shell
        .and_then(|value| {
            LOGIN_SHELLS
                .iter()
                .map(PathBuf::from)
                .find(|path| path.as_os_str() == value)
        })
        .filter(|path| executable(path));
    let mut shells = Vec::with_capacity(2);
    if let Some(user) = user {
        shells.push(user);
    }
    if shells.first() != Some(&zsh) {
        shells.push(zsh);
    }
    shells
}

fn shell_args(shell: &Path, name: &str) -> Vec<OsString> {
    if shell.file_name() == Some(OsStr::new("fish")) {
        vec![
            OsString::from("-l"),
            OsString::from("-c"),
            OsString::from(format!(
                "set -l p (command -v {name} 2>/dev/null); and printf '{PATH_MARKER}%s\\n' \"$p\""
            )),
        ]
    } else {
        vec![
            OsString::from("-lc"),
            OsString::from(format!(
                "if p=$(command -v {name} 2>/dev/null); then printf '{PATH_MARKER}%s\\n' \"$p\"; fi"
            )),
        ]
    }
}

fn shell_spec(home: &Path, shell: &Path, name: &str) -> ProbeSpec {
    ProbeSpec {
        program: shell.to_path_buf(),
        // command -v prints nothing on failure, and the marker keeps a profile's
        // own output from being read as the answer.
        args: shell_args(shell, name),
        env: vec![(OsString::from("HOME"), home.as_os_str().to_os_string())],
        work_dir: home.join("Library/Application Support/Tada/work"),
        input: ProbeInput::Null,
        timeout: TIMEOUT,
    }
}

fn marked_path(output: &[u8]) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(output);
    text.lines()
        .filter_map(|line| line.trim().strip_prefix(PATH_MARKER))
        .map(str::trim)
        .map(PathBuf::from)
        .find(|path| path.is_absolute() && executable_file(path))
}

fn lookup_with(shells: &[PathBuf], home: &Path, name: &str) -> Option<PathBuf> {
    shells.iter().find_map(|shell| {
        let output = crate::probe::run(&shell_spec(home, shell, name)).ok()?;
        marked_path(&output)
    })
}

pub fn shell_lookup(name: &str) -> Option<PathBuf> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let shell = std::env::var_os("SHELL");
    let shells = login_shells(shell.as_deref(), &executable_file);
    lookup_with(&shells, &home, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn temp_home(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ai-quota-detect-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn no_shell(_: &str) -> Option<PathBuf> {
        None
    }

    #[test]
    fn vendors_need_both_a_marker_and_a_program() {
        let home = temp_home("basic");
        let search = vec![home.join(".local/bin")];
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        make_executable(&home.join(".local/bin/claude"));
        // A marker without a program is not installed.
        std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();

        let found = detect(&home, &search, &no_shell);
        assert_eq!(
            found,
            vec![Installed {
                vendor: Vendor::Claude,
                program: Some(home.join(".local/bin/claude")),
            }]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_program_that_is_not_executable_does_not_count() {
        let home = temp_home("mode");
        let search = vec![home.join(".local/bin")];
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::write(home.join(".local/bin/claude"), "not executable").unwrap();

        let calls = Cell::new(0);
        let shell = |_: &str| {
            calls.set(calls.get() + 1);
            None
        };
        assert!(detect(&home, &search, &shell).is_empty());
        assert_eq!(calls.get(), 1, "the shell is asked once, then not again");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_shell_is_asked_once_per_missing_program() {
        let home = temp_home("shell");
        let search = vec![home.join(".local/bin")];
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "not json, never opened").unwrap();
        let claude = home.join("bin/claude");
        let codex = home.join("bin/codex");
        make_executable(&claude);
        make_executable(&codex);

        let calls = std::cell::RefCell::new(Vec::new());
        let shell = |name: &str| {
            calls.borrow_mut().push(name.to_string());
            Some(home.join("bin").join(name))
        };
        let found = detect(&home, &search, &shell);
        // One lookup per program, in vendor order, so both are found.
        assert_eq!(&*calls.borrow(), &["claude", "codex"]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].vendor, Vendor::Claude);
        assert_eq!(found[0].program.as_deref(), Some(claude.as_path()));
        assert_eq!(found[1].vendor, Vendor::Codex);
        assert_eq!(found[1].program.as_deref(), Some(codex.as_path()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_program_in_the_folders_needs_no_shell_lookup() {
        let home = temp_home("noshell");
        let search = vec![home.join(".local/bin")];
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        make_executable(&home.join(".local/bin/claude"));

        let calls = Cell::new(0);
        let shell = |_: &str| {
            calls.set(calls.get() + 1);
            None
        };
        assert_eq!(detect(&home, &search, &shell).len(), 1);
        assert_eq!(calls.get(), 0);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_shell_command_marks_its_answer() {
        let home = Path::new("/Users/user");
        let spec = shell_spec(home, Path::new("/bin/zsh"), "claude");
        assert_eq!(
            spec.work_dir,
            home.join("Library/Application Support/Tada/work")
        );
        let command = spec.args[1].to_string_lossy().into_owned();
        assert!(command.contains("command -v claude"), "{command}");
        assert!(command.contains(PATH_MARKER), "{command}");
        assert!(command.contains("2>/dev/null"), "{command}");
    }

    fn all_executable(_: &Path) -> bool {
        true
    }

    #[test]
    fn login_shell_each_accepted_path_is_tried_first() {
        for path in LOGIN_SHELLS {
            let shells = login_shells(Some(OsStr::new(path)), &all_executable);
            assert_eq!(shells.first().unwrap(), Path::new(path), "{path}");
            if path == "/bin/zsh" {
                assert_eq!(shells, vec![PathBuf::from("/bin/zsh")]);
            } else {
                assert_eq!(
                    shells,
                    vec![PathBuf::from(path), PathBuf::from("/bin/zsh")],
                    "{path}"
                );
            }
        }
    }

    #[test]
    fn login_shell_rejected_values_give_only_zsh() {
        for value in [
            "",
            "zsh",
            "/bin/sh",
            "/usr/bin/bash",
            "/opt/homebrew/bin/fish ",
            "/bin/zsh-evil",
        ] {
            assert_eq!(
                login_shells(Some(OsStr::new(value)), &all_executable),
                vec![PathBuf::from("/bin/zsh")],
                "{value:?}"
            );
        }
        assert_eq!(
            login_shells(None, &all_executable),
            vec![PathBuf::from("/bin/zsh")]
        );
    }

    #[test]
    fn login_shell_must_be_an_executable_file() {
        assert_eq!(
            login_shells(Some(OsStr::new("/bin/bash")), &|_| false),
            vec![PathBuf::from("/bin/zsh")]
        );
    }

    #[test]
    fn login_shell_never_runs_zsh_twice() {
        for value in ["/bin/zsh", "/bin/bash", "/bin/sh", "nonsense"] {
            let shells = login_shells(Some(OsStr::new(value)), &all_executable);
            assert_eq!(
                shells
                    .iter()
                    .filter(|path| path.as_path() == Path::new("/bin/zsh"))
                    .count(),
                1,
                "{value}"
            );
        }
    }

    #[test]
    fn login_shell_posix_command_for_zsh_and_bash() {
        for shell in ["/bin/zsh", "/bin/bash", "/opt/homebrew/bin/bash"] {
            let spec = shell_spec(Path::new("/Users/user"), Path::new(shell), "claude");
            assert_eq!(spec.args.len(), 2, "{shell}");
            assert_eq!(spec.args[0], OsString::from("-lc"), "{shell}");
            let command = spec.args[1].to_string_lossy().into_owned();
            assert_eq!(
                command,
                "if p=$(command -v claude 2>/dev/null); then printf 'AI_QUOTA_PATH:%s\\n' \"$p\"; fi",
                "{shell}"
            );
        }
    }

    #[test]
    fn login_shell_fish_arguments() {
        for shell in ["/opt/homebrew/bin/fish", "/usr/local/bin/fish"] {
            let spec = shell_spec(Path::new("/Users/user"), Path::new(shell), "claude");
            assert_eq!(
                spec.args,
                vec![
                    OsString::from("-l"),
                    OsString::from("-c"),
                    OsString::from(
                        "set -l p (command -v claude 2>/dev/null); and printf 'AI_QUOTA_PATH:%s\\n' \"$p\""
                    ),
                ],
                "{shell}"
            );
        }
    }

    #[test]
    fn login_shell_fallback_order() {
        let shells = login_shells(Some(OsStr::new("/opt/homebrew/bin/fish")), &all_executable);
        assert_eq!(
            shells,
            vec![
                PathBuf::from("/opt/homebrew/bin/fish"),
                PathBuf::from("/bin/zsh"),
            ]
        );
    }

    #[test]
    fn login_shell_second_shell_can_find_the_program() {
        let home = temp_home("fallback");
        let claude = home.join("bin/claude");
        make_executable(&claude);
        let first = home.join("shells/first");
        let second = home.join("shells/second");
        make_executable(&first);
        make_executable(&second);
        std::fs::write(&first, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::write(
            &second,
            format!(
                "#!/bin/sh\nprintf '{PATH_MARKER}%s\\n' {}\n",
                claude.display()
            ),
        )
        .unwrap();

        let shells = vec![first, second];
        assert_eq!(lookup_with(&shells, &home, "claude"), Some(claude));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_profile_line_is_never_taken_for_the_answer() {
        let home = temp_home("marked");
        let real = home.join("bin/claude");
        make_executable(&real);
        let output = format!("Welcome to zsh\n/bin/ls\n{PATH_MARKER}{}\n", real.display());
        assert_eq!(marked_path(output.as_bytes()), Some(real.clone()));
        // An unmarked absolute executable line is profile noise.
        let output = format!("/bin/ls\n{PATH_MARKER}claude\n");
        assert_eq!(marked_path(output.as_bytes()), None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_shell_answer_must_be_an_absolute_executable() {
        let home = temp_home("absshell");
        let search: Vec<PathBuf> = Vec::new();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let shell = |_: &str| Some(PathBuf::from("claude"));
        assert!(detect(&home, &search, &shell).is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn deepseek_comes_from_pis_auth_file() {
        let home = temp_home("deepseek");
        std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
        std::fs::write(
            home.join(".pi/agent/auth.json"),
            br#"{"codex":{"key":"x"}}"#,
        )
        .unwrap();
        assert!(detect(&home, &[], &no_shell).is_empty());

        std::fs::write(
            home.join(".pi/agent/auth.json"),
            br#"{"deepseek":{"key":"sk-test"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect(&home, &[], &no_shell),
            vec![Installed {
                vendor: Vendor::DeepSeek,
                program: None,
            }]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn moonshot_comes_from_pis_auth_file() {
        let home = temp_home("moonshot");
        std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
        std::fs::write(
            home.join(".pi/agent/auth.json"),
            br#"{"openai-codex":{"access":"x"},"moonshotai":{"key":"sk-test"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect(&home, &[], &no_shell),
            vec![Installed {
                vendor: Vendor::Moonshot,
                program: None,
            }]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_pi_entry_counts_even_when_it_holds_an_oauth_login() {
        let home = temp_home("oauth");
        std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
        std::fs::write(
            home.join(".pi/agent/auth.json"),
            br#"{"openai-codex":{"type":"oauth","access":"x"},"moonshotai":{"type":"oauth","refresh":"y"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect(&home, &[], &no_shell),
            vec![Installed {
                vendor: Vendor::Moonshot,
                program: None,
            }]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn order_is_always_the_vendor_order() {
        let home = temp_home("order");
        let search = vec![home.join(".local/bin")];
        for (marker, program) in [(".gemini/antigravity-cli", "agy"), (".claude", "claude")] {
            std::fs::create_dir_all(home.join(marker)).unwrap();
            make_executable(&home.join(".local/bin").join(program));
        }
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "{}").unwrap();
        make_executable(&home.join(".local/bin/codex"));
        std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
        std::fs::write(
            home.join(".pi/agent/auth.json"),
            br#"{"deepseek":{"key":"sk-test"}}"#,
        )
        .unwrap();

        let vendors: Vec<Vendor> = detect(&home, &search, &no_shell)
            .into_iter()
            .map(|item| item.vendor)
            .collect();
        assert_eq!(
            vendors,
            vec![
                Vendor::Claude,
                Vendor::Codex,
                Vendor::Antigravity,
                Vendor::DeepSeek
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn search_folders_are_the_three_gui_visible_ones() {
        let home = Path::new("/Users/user");
        assert_eq!(
            search_dirs(home),
            vec![
                PathBuf::from("/Users/user/.local/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
            ]
        );
    }
}
