//! `cash --agent-bash`: `agent\bash.exe` beside `cash.exe`, a hard link to it, for Claude
//! Code.
//!
//! Claude Code on Windows runs its commands in the Bash that `CLAUDE_CODE_GIT_BASH_PATH`
//! names, and since its 2.1.219 only in a file named `bash.exe` (or `bash`, `sh.exe`,
//! `sh`); a `cash.exe` there is passed over for Git Bash. A hard link costs no space, and
//! cash started as `bash.exe` is cash in Bash's mode. It is in a directory of its own, never
//! on `PATH`, where a `bash.exe` would come before Git Bash's and WSL's for every program.
//!
//! Both installers make it in the version directory, so `current\agent\bash.exe` is the
//! new version's after each upgrade, and the old one goes with its directory. A running
//! one keeps its directory until it ends, as a running `cash.exe` does.

use std::path::{Path, PathBuf};

/// The directory beside `cash.exe` that holds the link.
const DIRECTORY: &str = "agent";

/// The name Claude Code takes a Bash by.
const NAME: &str = "bash.exe";

const USAGE: &str = "usage: cash --agent-bash\n\
                     Makes agent\\bash.exe beside cash.exe, a hard link to it, for Claude Code.";

/// What [`make`] found.
pub enum Made {
    /// The link was made, or made again for this `cash.exe`.
    Made,
    /// It was there already, a link to this `cash.exe`.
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

/// [`make`] the link beside `exe` and say so in one line; the path Claude Code should
/// name it by, [`stable_path`].
///
/// # Errors
///
/// The directory or the link that could not be made, named.
pub fn make_and_say(exe: &Path) -> Result<PathBuf, String> {
    let made = make(exe)?;
    let path = stable_path(exe);
    println!(
        "cash: {} {}",
        cash_win32::path::to_backslash(&path),
        match made {
            Made::Made => "made, a link to this cash",
            Made::Current => "is this cash already",
        }
    );
    Ok(path)
}

/// `agent\bash.exe` beside `exe`, a hard link to it, made or made again.
///
/// # Errors
///
/// The directory or the link that could not be made, named.
pub fn make(exe: &Path) -> Result<Made, String> {
    let dir = exe
        .parent()
        .ok_or("cash.exe has no directory")?
        .join(DIRECTORY);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", render(&dir)))?;
    crate::link_tools::sweep_set_aside(&dir);
    let link = dir.join(NAME);
    if link.exists() {
        if cash_win32::fs::same_file(&link, exe) {
            return Ok(Made::Current);
        }
        // An older cash.exe's, as a build in place leaves it: the directory is cash's own.
        crate::link_tools::remove_or_set_aside(&link)
            .map_err(|e| format!("{}: {e}", render(&link)))?;
    }
    std::fs::hard_link(exe, &link).map_err(|e| format!("{}: {e}", render(&link)))?;
    Ok(Made::Made)
}

/// The link as Claude Code should name it: through the `current` junction of Scoop's
/// install or the installer's, which the next version's link takes over; the version's own
/// otherwise.
pub fn stable_path(exe: &Path) -> PathBuf {
    let base = cash_win32::install_layout::layout(exe, cash_win32::junction::is_junction)
        .map_or_else(
            || exe.parent().map_or_default(Path::to_path_buf),
            |layout| layout.current,
        );
    base.join(DIRECTORY).join(NAME)
}

fn render(path: &Path) -> String {
    cash_win32::path::render(path)
}
