//! `cash --agent-bash`: `agent\bash.exe` and `agent\sh.exe` beside `cash.exe`, hard links to
//! it, for Claude Code and for the programs cash starts.
//!
//! Claude Code on Windows runs its commands in the Bash that `CLAUDE_CODE_GIT_BASH_PATH`
//! names, and since its 2.1.219 only in a file named `bash.exe` (or `bash`, `sh.exe`,
//! `sh`); a `cash.exe` there is passed over for Git Bash. A hard link costs no space, and
//! cash started as `bash.exe` is cash in Bash's mode, as `sh.exe` in POSIX mode.
//!
//! They are in a directory of their own, never on the user or the machine `PATH`, where a
//! `bash.exe` would come before Git Bash's and WSL's for every program. cash puts it first on
//! its own `PATH` as it starts, when it is not on it yet
//! (`cash_win32::install_layout::shells_directory`), so a program started from cash that
//! looks for `sh` or `bash` gets cash, as one started from Git Bash gets Git's; a PATH a
//! parent arranged stays as given.
//!
//! Both installers make them in the version directory, so `current\agent\bash.exe` is the
//! new version's after each upgrade, and the old one goes with its directory. A running
//! one keeps its directory until it ends, as a running `cash.exe` does.

use std::path::{Path, PathBuf};

use cash_win32::install_layout::{SHELL_NAMES, own_shells_directory, stable_shells_directory};

/// The name Claude Code takes a Bash by.
const NAME: &str = SHELL_NAMES[0];

const USAGE: &str = "usage: cash --agent-bash\n\
                     Makes agent\\bash.exe and agent\\sh.exe beside cash.exe, hard links to it, \
                     for Claude Code\nand for the programs cash starts.";

/// What [`make`] found.
pub enum Made {
    /// A link was made, or made again for this `cash.exe`.
    Made,
    /// Both were there already, links to this `cash.exe`.
    Current,
}

/// `cash --agent-bash`: the process exit status, or `None` when the command line is not it.
pub fn command(args: &[String]) -> Option<u8> {
    if args.get(1).map(String::as_str) != Some("--agent-bash") {
        return None;
    }
    match args.get(2).map(String::as_str) {
        None => {}
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return Some(0);
        }
        Some(other) => {
            eprintln!("cash: unexpected argument `{other}`\n{USAGE}");
            return Some(2);
        }
    }
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("cash: cannot find cash.exe: {e}");
            return Some(1);
        }
    };
    match make_and_say(&exe) {
        Ok(path) => {
            let shown = cash_win32::path::to_backslash(&path);
            println!(
                "For Claude Code, in ~/.claude/settings.json:\n  \"env\": {{ \
                 \"CLAUDE_CODE_GIT_BASH_PATH\": \"{}\" }}",
                shown.replace('\\', "\\\\")
            );
            println!("or run: cash --claude-code, which writes it for you");
            Some(0)
        }
        Err(message) => {
            eprintln!("cash: {message}");
            Some(1)
        }
    }
}

/// [`make`] the links beside `exe` and say so in one line; the path Claude Code should
/// name it by, [`stable_path`].
///
/// # Errors
///
/// The directory or the link that could not be made, named.
pub fn make_and_say(exe: &Path) -> Result<PathBuf, String> {
    let made = make(exe)?;
    let path = stable_path(exe);
    println!(
        "cash: {} and sh.exe {}",
        cash_win32::path::to_backslash(&path),
        match made {
            Made::Made => "made, links to this cash",
            Made::Current => "are this cash already",
        }
    );
    Ok(path)
}

/// `agent\bash.exe` and `agent\sh.exe` beside `exe`, hard links to it, made or made again.
///
/// # Errors
///
/// The directory or the link that could not be made, named.
pub fn make(exe: &Path) -> Result<Made, String> {
    let dir = own_shells_directory(exe).ok_or("cash.exe has no directory")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", render(&dir)))?;
    crate::link_tools::sweep_set_aside(&dir);
    let mut found = Made::Current;
    for name in SHELL_NAMES {
        let link = dir.join(name);
        if link.exists() {
            if cash_win32::fs::same_file(&link, exe) {
                continue;
            }
            // An older cash.exe's, as a build in place leaves it: the directory is cash's own.
            crate::link_tools::remove_or_set_aside(&link)
                .map_err(|e| format!("{}: {e}", render(&link)))?;
        }
        std::fs::hard_link(exe, &link).map_err(|e| format!("{}: {e}", render(&link)))?;
        found = Made::Made;
    }
    Ok(found)
}

/// The link as Claude Code should name it: through the `current` junction of Scoop's
/// install or the installer's, which the next version's link takes over; the version's own
/// otherwise.
pub fn stable_path(exe: &Path) -> PathBuf {
    stable_directory(exe).join(NAME)
}

/// The directory of the links as cash puts it on `PATH`, through `current` as
/// [`stable_path`] is.
pub fn stable_directory(exe: &Path) -> PathBuf {
    stable_shells_directory(exe).unwrap_or_default()
}

fn render(path: &Path) -> String {
    cash_win32::path::render(path)
}
