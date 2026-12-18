//! Opens a vendor's command line tool in a new terminal window.
//!
//! Tada writes a small `.command` file and asks macOS to open it, so it opens
//! in whichever app handles those files (Terminal unless the user chose
//! another), with no Automation permission prompt.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

use crate::model::Vendor;

/// The vendors whose menu rows offer to open their command line tool.
pub fn launches(vendor: Vendor) -> bool {
    matches!(vendor, Vendor::Claude | Vendor::Codex | Vendor::Antigravity)
}

pub fn title(vendor: Vendor) -> String {
    format!("Open {} in Terminal", vendor.name())
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The script that runs `program` from the home folder, then leaves the user in
/// their own shell. Terminal runs it from the login shell, so the tool sees the
/// user's PATH. `None` for a path that is not UTF-8.
pub fn script(program: &Path) -> Option<String> {
    let program = quote(program.to_str()?);
    Some(format!(
        "#!/bin/sh\n\
         # Written by Tada each time you open this tool from its menu.\n\
         cd \"$HOME\" || exit 1\n\
         {program}\n\
         exec \"${{SHELL:-/bin/zsh}}\" -l\n"
    ))
}

/// Where the script for `vendor` lives.
pub fn script_path(home: &Path, vendor: Vendor) -> PathBuf {
    home.join("Library/Application Support/Tada/Terminal")
        .join(format!("{}.command", vendor.name()))
}

/// Replaces the script in one step, readable and runnable by the user only.
pub fn write_script(path: &Path, contents: &str) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(directory)?;
    let temporary = path.with_extension("command.tmp");
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&temporary)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// Writes the script for `vendor` and opens it.
pub fn open(home: &Path, vendor: Vendor, program: &Path) -> io::Result<()> {
    let contents = script(program).ok_or(io::ErrorKind::InvalidInput)?;
    let path = script_path(home, vendor);
    write_script(&path, &contents)?;
    let path = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    if NSWorkspace::sharedWorkspace().openURL(&url) {
        Ok(())
    } else {
        Err(io::Error::other("macOS could not open the terminal script"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_command_line_vendors_launch() {
        let launching: Vec<Vendor> = Vendor::ALL
            .into_iter()
            .filter(|vendor| launches(*vendor))
            .collect();
        assert_eq!(
            launching,
            [Vendor::Claude, Vendor::Codex, Vendor::Antigravity]
        );
        assert_eq!(title(Vendor::Codex), "Open Codex in Terminal");
    }

    #[test]
    fn the_script_runs_the_tool_from_home_then_the_shell() {
        let script = script(Path::new("/opt/homebrew/bin/codex")).unwrap();
        assert_eq!(
            script.lines().collect::<Vec<_>>(),
            [
                "#!/bin/sh",
                "# Written by Tada each time you open this tool from its menu.",
                "cd \"$HOME\" || exit 1",
                "'/opt/homebrew/bin/codex'",
                "exec \"${SHELL:-/bin/zsh}\" -l",
            ]
        );
    }

    #[test]
    fn a_quote_in_the_path_stays_inside_the_quotes() {
        let script = script(Path::new("/Users/o'neil/bin/$(claude)")).unwrap();
        assert!(
            script.contains(r"'/Users/o'\''neil/bin/$(claude)'"),
            "{script}"
        );
    }

    #[test]
    fn the_script_is_replaced_whole_and_private() {
        let dir = std::env::temp_dir().join(format!("tada-launch-{}", std::process::id()));
        let path = dir.join("Terminal/Claude.command");
        write_script(&path, "first").unwrap();
        write_script(&path, "second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(!path.with_extension("command.tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scripts_live_in_the_app_folder() {
        assert_eq!(
            script_path(Path::new("/Users/me"), Vendor::Antigravity),
            Path::new("/Users/me/Library/Application Support/Tada/Terminal/Antigravity.command")
        );
    }
}
