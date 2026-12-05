//! The setup's entry in Windows' list of installed apps.
//!
//! The per-user setup (Inno Setup) writes a key under
//! `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Uninstall`, named by its
//! `AppId`, which Settings > Apps and `winget list` read: the version it installed is
//! `DisplayVersion`, with the major and minor numbers in four DWORDs as well
//! (`MajorVersion`, `MinorVersion`, `VersionMajor`, `VersionMinor`). `cash --update`
//! installs later versions from the release zip, not through the setup, so the finishing
//! step of each version writes its own version there; otherwise the list kept the setup's,
//! and `winget upgrade` offered a version already installed.

use std::io;
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, RegOpenKeyExW,
    RegSetValueExW,
};

use crate::classes::{Key, os_error, read_string, set_string};
use crate::wide::to_wide_nul;

/// A key under `HKEY_CURRENT_USER` to use in place of the setup's entry. Tests set it, so
/// no test run reads or writes the user's real list of apps.
pub const KEY_VAR: &str = "CASH_UNINSTALL_KEY";

/// The setup's `AppId` (`packaging/inno/cash.iss`) with Inno's `_is1` after it.
const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B7E3A0C4-5D2F-4F4B-9E8A-7C1D2B3E4F50}_is1";

/// Inno's value naming the install directory, without a trailing backslash.
const APP_PATH: &str = "Inno Setup: App Path";

/// Inno's other value naming it, with a trailing backslash; written only when not empty.
const INSTALL_LOCATION: &str = "InstallLocation";

/// Writes `version` into the setup's entry for the install at `root`; whether it did.
///
/// No entry, or one for another directory, is left alone: a cash finished into a
/// directory the setup did not make has no entry of its own.
///
/// # Errors
///
/// An entry for `root` whose values could not be written.
pub fn set_version(root: &Path, version: &str) -> io::Result<bool> {
    let path = std::env::var(KEY_VAR).unwrap_or_else(|_| ENTRY.to_owned());
    let installed = read_string(HKEY_CURRENT_USER, &path, Some(APP_PATH))
        .filter(|dir| !dir.is_empty())
        .or_else(|| read_string(HKEY_CURRENT_USER, &path, Some(INSTALL_LOCATION)));
    let Some(installed) = installed else {
        return Ok(false);
    };
    if !same_directory(Path::new(&installed), root) {
        return Ok(false);
    }
    let Some(key) = open(&path)? else {
        return Ok(false);
    };
    set_string(&key, Some("DisplayVersion"), version)?;
    if let Some((major, minor)) = major_minor(version) {
        for (name, number) in [
            ("MajorVersion", major),
            ("MinorVersion", minor),
            ("VersionMajor", major),
            ("VersionMinor", minor),
        ] {
            set_dword(&key, name, number)?;
        }
    }
    Ok(true)
}

/// The major and minor numbers of `version`, as Inno reads them from its `AppVersion`: the
/// text before the first dot and the text between the first and the second. None when
/// either is not a number, and Inno then writes neither.
fn major_minor(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |part| part.parse().ok())?;
    Some((major, minor))
}

/// Whether `a` and `b` name the same directory: both resolved, compared without case.
fn same_directory(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase(),
        _ => false,
    }
}

/// The key at `path` under `HKEY_CURRENT_USER`, opened to read and set values; None when
/// there is none. Never created: the entry is the setup's.
fn open(path: &str) -> io::Result<Option<Key>> {
    let subkey = to_wide_nul(path);
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: the subkey is NUL-terminated; `handle` receives the key, which `Key` closes.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            &raw mut handle,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(Some(Key(handle))),
        ERROR_FILE_NOT_FOUND => Ok(None),
        other => Err(os_error(other)),
    }
}

fn set_dword(key: &Key, name: &str, value: u32) -> io::Result<()> {
    let name = to_wide_nul(name);
    let data = value.to_le_bytes();
    // SAFETY: the key is open for setting values; the name is NUL-terminated; `data` is
    // the four bytes of a DWORD.
    let status = unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, REG_DWORD, data.as_ptr(), 4) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(os_error(status))
    }
}

#[cfg(test)]
mod tests {
    use super::major_minor;

    #[test]
    fn major_and_minor_are_read_as_inno_reads_them() {
        assert_eq!(major_minor("2.5.4"), Some((2, 5)));
        assert_eq!(major_minor("10.0"), Some((10, 0)));
        assert_eq!(major_minor("3"), Some((3, 0)));
        assert_eq!(major_minor("2.x.1"), None);
        assert_eq!(major_minor("2.5.4-rc1"), Some((2, 5)));
        assert_eq!(major_minor(""), None);
    }
}
