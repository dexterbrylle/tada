use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::model::Vendor;
use crate::probe::{ProbeInput, ProbeSpec, TIMEOUT};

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

/// Pi stores its credentials in `~/.pi/agent/auth.json`. Only existence of the
/// DeepSeek entry matters here; the file is parsed again by the DeepSeek probe.
fn pi_has_deepseek(home: &Path) -> bool {
    let bytes = std::fs::read(home.join(".pi/agent/auth.json"));
    let Ok(bytes) = bytes else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    value
        .get("deepseek")
        .map(serde_json::Value::is_object)
        .unwrap_or(false)
}

pub fn detect(
    home: &Path,
    search: &[PathBuf],
    shell: &dyn Fn(&str) -> Option<PathBuf>,
) -> Vec<Installed> {
    let mut installed = Vec::new();
    let mut shell_used = false;

    for vendor in Vendor::ALL {
        let (name, marker) = match vendor {
            Vendor::Claude => ("claude", home.join(".claude")),
            Vendor::Codex => ("codex", home.join(".codex/auth.json")),
            Vendor::Antigravity => ("agy", home.join(".gemini/antigravity-cli")),
            Vendor::DeepSeek => {
                if pi_has_deepseek(home) {
                    installed.push(Installed {
                        vendor,
                        program: None,
                    });
                }
                continue;
            }
        };

        // The setup marker comes first: a vendor that was never set up costs no
        // search and never reaches the login shell.
        if !marker.exists() {
            continue;
        }
        let found = find_program(search, name).or_else(|| {
            if shell_used {
                return None;
            }
            shell_used = true;
            shell(name).filter(|path| path.is_absolute() && executable_file(path))
        });
        if let Some(program) = found {
            installed.push(Installed {
                vendor,
                program: Some(program),
            });
        }
    }
    installed
}

pub fn shell_lookup(name: &str) -> Option<PathBuf> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let spec = ProbeSpec {
        program: PathBuf::from("/bin/zsh"),
        args: vec![
            OsString::from("-lc"),
            OsString::from(format!("command -v {name}")),
        ],
        env: vec![(OsString::from("HOME"), home.as_os_str().to_os_string())],
        work_dir: std::env::temp_dir().join("ai-quota-shell"),
        input: ProbeInput::Null,
        timeout: TIMEOUT,
    };
    let output = crate::probe::run(&spec).ok()?;
    let text = String::from_utf8_lossy(&output);
    // A login shell may print startup text; the answer is an absolute path.
    text.lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .find(|path| path.is_absolute() && executable_file(path))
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
    fn the_shell_is_only_asked_for_a_set_up_program_missing_from_the_folders() {
        let home = temp_home("shell");
        let search = vec![home.join(".local/bin")];
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "not json, never opened").unwrap();
        let fake = home.join("bin/claude");
        make_executable(&fake);

        let calls = Cell::new(0);
        let shell = |name: &str| {
            calls.set(calls.get() + 1);
            if name == "claude" {
                Some(fake.clone())
            } else {
                Some(home.join("bin/../bin/codex"))
            }
        };
        let found = detect(&home, &search, &shell);
        assert_eq!(calls.get(), 1, "at most one shell lookup per detect call");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].vendor, Vendor::Claude);
        assert_eq!(found[0].program.as_deref(), Some(fake.as_path()));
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
        assert_eq!(vendors, Vendor::ALL.to_vec());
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
