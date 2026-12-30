//! Where Claude Code keeps its user settings, and whether Claude Code is on this machine:
//! for `cash --claude-code`, the installer and the portable offer's question about it.
//!
//! Claude Code reads its user settings from `settings.json` in `%CLAUDE_CONFIG_DIR%` when
//! that is set, and in `%USERPROFILE%\.claude` otherwise. The CLI, the VS Code extension
//! and the desktop app all make that directory on their first run, so it is the surest
//! sign of Claude Code; a `claude` command on `PATH` and the native install's
//! `%USERPROFILE%\.local\bin\claude.exe` are the others.

use std::path::PathBuf;

/// The variable that names Claude Code's settings directory in place of `~/.claude`.
pub const CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";

/// For the tests: `1` says Claude Code is on this machine, `0` that it is not, whatever
/// the machine has.
pub const DETECTED_VAR: &str = "CASH_CLAUDE_CODE_DETECTED";

/// The directory of Claude Code's user settings, or `None` when neither variable is set.
#[must_use]
pub fn settings_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CONFIG_DIR_VAR).filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("USERPROFILE").filter(|home| !home.is_empty())?;
    Some(PathBuf::from(home).join(".claude"))
}

/// Claude Code's user settings file, `settings.json` in [`settings_directory`].
#[must_use]
pub fn settings_file() -> Option<PathBuf> {
    settings_directory().map(|dir| dir.join("settings.json"))
}

/// Whether Claude Code is on this machine: its settings directory exists, a `claude`
/// command is on `PATH`, or the native install's `claude.exe` is there.
#[must_use]
pub fn detected() -> bool {
    match std::env::var(DETECTED_VAR).as_deref() {
        Ok("1") => return true,
        Ok("0") => return false,
        _ => {}
    }
    if settings_directory().is_some_and(|dir| dir.is_dir()) {
        return true;
    }
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            ["claude.exe", "claude.cmd", "claude"]
                .iter()
                .any(|name| dir.join(name).is_file())
        })
    });
    on_path
        || std::env::var_os("USERPROFILE")
            .is_some_and(|home| PathBuf::from(home).join(r".local\bin\claude.exe").is_file())
}
