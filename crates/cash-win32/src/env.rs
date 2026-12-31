//! Environment variables — **D5**, **D31**.
//!
//! Two separate problems that both bite immediately on Windows.
//!
//! **D31 — case.** Windows environment blocks conventionally use `Path`, `ProgramFiles`,
//! `Temp`, `UserProfile`. Bash lookup is case-sensitive. §9 measured the consequence:
//! `$PATH` and `$TEMP` resolve, `$Path` and `$Temp` come back empty. Left alone on a
//! less forgiving environment block, `$PATH` itself would be empty — probably the
//! highest-frequency breakage available.
//!
//! **D5 — `PATH` is the one variable cash translates.** Scripts see the Unix form,
//! colon-separated with `/c/...`, so `IFS=: read -ra dirs <<< "$PATH"` works. Children
//! get the Windows form, semicolon-separated, so `terraform.exe` understands it. No
//! other variable is touched: `GOPATH`, `PYTHONPATH` and `CLASSPATH` pass through
//! verbatim, because a known-list would be a maintenance surface and a source of silent
//! surprise.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::path;

/// POSIX names that normalise to uppercase on import (D31), so scripts see the spelling
/// they expect regardless of how Windows spelled it. With the Windows names Git Bash
/// (Cygwin) upper-cases, so `$ComSpec` and `$windir` are `$COMSPEC` and `$WINDIR` in both;
/// `OneDrive`, `ProgramData` and `PSModulePath` keep their spelling in both (XC-6).
const POSIX_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "USER",
    "USERNAME",
    "SHELL",
    "PWD",
    "OLDPWD",
    "LANG",
    "LC_ALL",
    "TERM",
    "EDITOR",
    "VISUAL",
    "HOSTNAME",
    "PATHEXT",
    "COMSPEC",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "COMMONPROGRAMFILES",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "WINDIR",
    "HOMEDRIVE",
    "HOMEPATH",
];

/// The environment block `CreateProcessW` takes with `CREATE_UNICODE_ENVIRONMENT`:
/// `NAME=value` strings in UTF-16, each ending in a null, sorted by name without regard
/// to case as Windows keeps them (some programs rely on it), and a null after the last.
///
/// `detach`'s spawn and the test pseudo console's each built one (XC-12); the console's
/// left an empty environment with one null where Windows wants two.
pub(crate) fn environment_block<N: AsRef<str>, V: AsRef<str>>(vars: &[(N, V)]) -> Vec<u16> {
    let mut sorted: Vec<&(N, V)> = vars.iter().collect();
    sorted.sort_by_key(|(name, _)| crate::fold::name_key(name.as_ref()));

    let mut block = Vec::new();
    for (name, value) in sorted {
        block.extend(name.as_ref().encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.as_ref().encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Canonicalise a variable name for storage (D31).
///
/// Well-known POSIX names become uppercase; everything else keeps the spelling it
/// arrived with, since inventing a canonical form for arbitrary names would be guessing.
#[must_use]
pub fn canonical_name(name: &str) -> Cow<'_, str> {
    let upper = name.to_ascii_uppercase();
    if POSIX_NAMES.contains(&upper.as_str()) {
        Cow::Owned(upper)
    } else {
        Cow::Borrowed(name)
    }
}

/// A case-insensitive environment, matching how Windows actually behaves.
#[derive(Debug, Default, Clone)]
pub struct Environment {
    /// Keyed by uppercase name; the value carries the display spelling.
    vars: BTreeMap<String, (String, String)>,
}

impl Environment {
    /// An empty environment.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Capture the current process environment, canonicalising names per D31.
    #[must_use]
    pub fn from_process() -> Self {
        let mut env = Self::new();
        for (key, value) in std::env::vars() {
            env.set(&key, &value);
        }
        env
    }

    /// Set a variable. Lookup is case-insensitive, so this overwrites any spelling.
    pub fn set(&mut self, name: &str, value: &str) {
        let display = canonical_name(name).into_owned();
        let key = crate::fold::name_key(&display);
        self.vars.insert(key, (display, value.to_string()));
    }

    /// Look a variable up, ignoring case (D31).
    ///
    /// `$PATH`, `$Path` and `$path` all resolve to the same variable — because on
    /// Windows they *are* the same variable.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars
            .get(&crate::fold::name_key(name))
            .map(|(_, v)| v.as_str())
    }

    /// Remove a variable, ignoring case.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.vars
            .remove(&crate::fold::name_key(name))
            .map(|(_, v)| v)
    }

    /// Whether a variable exists, ignoring case.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.vars.contains_key(&crate::fold::name_key(name))
    }

    /// Iterate over `(display name, value)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars.values().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// The value a *script* should see for `name` (D5).
    ///
    /// Identical to [`get`](Self::get) for everything except `PATH`, which is rendered
    /// Unix-style so scripts can split it on `:`.
    #[must_use]
    pub fn get_for_script(&self, name: &str) -> Option<Cow<'_, str>> {
        let value = self.get(name)?;
        if name.eq_ignore_ascii_case("PATH") {
            Some(Cow::Owned(path_to_unix(value)))
        } else {
            Some(Cow::Borrowed(value))
        }
    }

    /// Build the environment block for a child process (D5).
    ///
    /// `PATH` is converted to the semicolon-separated Windows form so that native
    /// executables understand it. Everything else is passed through verbatim, per D5.
    #[must_use]
    pub fn to_child_block(&self) -> Vec<(String, String)> {
        self.iter()
            .map(|(name, value)| {
                if name.eq_ignore_ascii_case("PATH") {
                    (name.to_string(), path_to_windows(value))
                } else {
                    (name.to_string(), value.to_string())
                }
            })
            .collect()
    }
}

/// Render a `PATH` in the Unix form scripts expect: `/c/tools:/c/Windows` (D5).
#[must_use]
pub fn path_to_unix(value: &str) -> String {
    split_path(value)
        .map(|entry| path::to_unix(Path::new(entry)))
        .collect::<Vec<_>>()
        .join(":")
}

/// Render a `PATH` in the Windows form native executables expect (D5).
#[must_use]
pub fn path_to_windows(value: &str) -> String {
    split_path(value)
        .map(|entry| path::render(&path::accept_path(entry)).replace('/', "\\"))
        .collect::<Vec<_>>()
        .join(";")
}

/// `value`, a `PATH` in the Unix form, with `directory` first when it is not on it at all.
///
/// As it was when `directory` is anywhere on it: a PATH a parent arranged stays as given
/// (git puts its exec path first, and git-subtree checks that it is), and a startup file's
/// own order stands.
#[must_use]
pub fn with_first_on_path(value: &str, directory: &Path) -> String {
    let entry = path::to_unix(directory);
    let is_entry = |other: &str| {
        crate::fold::name_key(other.trim_end_matches('/')) == crate::fold::name_key(&entry)
    };
    if value.split(':').any(is_entry) {
        return value.to_owned();
    }
    if value.is_empty() {
        return entry;
    }
    format!("{entry}:{value}")
}

/// The directories on this process's own `PATH`, as [`split_path`] reads it.
#[must_use]
pub fn process_path() -> Vec<PathBuf> {
    std::env::var_os("PATH").map_or_default(|value| path_directories(&value))
}

/// The directories on `value`, a `PATH` in either form.
#[must_use]
pub fn path_directories(value: &OsStr) -> Vec<PathBuf> {
    split_path(&value.to_string_lossy())
        .map(path::accept_path)
        .collect()
}

/// Split a `PATH` value into entries, accepting either separator.
///
/// Splitting a Unix-form value on `:` is not naive: an entry may still be spelled
/// `C:/tools`, because a script is free to write `PATH=C:/tools:$PATH`. A single
/// alphabetic segment followed by one starting with a slash is a drive letter, not a
/// separator, so the two are rejoined.
///
/// An entry comes without the double quotes around it: Windows' settings hold entries
/// such as `"C:\Program Files\x"`, which cmd searches as if they had none, and some
/// installer left one with a quote at its end only. No Windows name holds a quote, and one
/// passed on to a child process makes cmd, Go and Rust programs take every entry after it
/// as part of the quoted one.
pub fn split_path(value: &str) -> impl Iterator<Item = &str> {
    split_path_entries(value).filter(|entry| !entry.is_empty())
}

/// Split a shell search path while preserving empty entries.
///
/// Bash assigns a specific meaning to an empty entry: search the current directory at
/// that exact point. The ordinary Windows PATH bridge intentionally drops them, so
/// source-like operations use this stricter variant.
pub fn split_path_preserving_empty(value: &str) -> impl Iterator<Item = &str> {
    split_path_entries(value)
}

/// The entries of [`split_path`], the empty ones too; one that is only quotes is left out,
/// as it does not name the current directory the way an empty one does.
fn split_path_entries(value: &str) -> impl Iterator<Item = &str> {
    split_at_separators(value)
        .into_iter()
        .filter_map(|entry| match entry.trim_matches('"') {
            "" if !entry.is_empty() => None,
            unquoted => Some(unquoted),
        })
}

fn split_at_separators(value: &str) -> Vec<&str> {
    if value.contains(';') {
        // Semicolons are unambiguous: this is the Windows form.
        value.split(';').collect()
    } else {
        let raw: Vec<&str> = value.split(':').collect();

        // Where each segment starts in `value`. `split` consumed exactly one byte
        // between segments, so this is just a running sum — and it is what makes
        // rejoining a drive letter a borrow rather than an allocation.
        let mut starts: Vec<usize> = Vec::with_capacity(raw.len());
        let mut offset = 0usize;
        for segment in &raw {
            starts.push(offset);
            offset += segment.len() + 1;
        }

        let mut merged: Vec<&str> = Vec::with_capacity(raw.len());
        let mut index = 0;
        while index < raw.len() {
            let segment = raw[index];
            let next = raw.get(index + 1).copied();
            let letter = segment.trim_start_matches('"');
            let is_drive_letter = letter.len() == 1
                && letter.as_bytes()[0].is_ascii_alphabetic()
                && next.is_some_and(|n| n.starts_with('/') || n.starts_with('\\'));

            if let Some(next) = next.filter(|_| is_drive_letter) {
                // Rejoin `C` + `/tools` into the original `C:/tools`, colon included.
                let start = starts[index];
                let end = starts[index + 1] + next.len();
                merged.push(value.get(start..end).unwrap_or(segment));
                index += 2;
            } else {
                merged.push(segment);
                index += 1;
            }
        }
        merged
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{environment_block, with_first_on_path};

    #[test]
    fn a_directory_goes_first_on_path_only_when_it_is_not_there() {
        let first = |value| with_first_on_path(value, Path::new(r"C:\cash\current\agent"));
        // Not there, and an empty PATH gets no empty entry, which is the current directory.
        assert_eq!(first("/c/a:/c/b"), "/c/cash/current/agent:/c/a:/c/b");
        assert_eq!(first(""), "/c/cash/current/agent");
        // Further on, in any case: as it was, since a parent put something before it on
        // purpose (git its exec path), as does a startup file.
        let further = "../xp:/c/a:/C/Cash/Current/Agent/:/c/b";
        assert_eq!(first(further), further);
        // First already: as it was, to the letter.
        let there = "/c/CASH/current/agent:/c/a";
        assert_eq!(first(there), there);
        // A longer name is another directory.
        assert_eq!(
            first("/c/cash/current/agents"),
            "/c/cash/current/agent:/c/cash/current/agents"
        );
    }

    /// Sorted without regard to case, each string ended, and two nulls for none (XC-12).
    #[test]
    fn an_environment_block_is_sorted_and_ends_in_two_nulls() {
        let block = environment_block(&[("b", "2"), ("A", "1")]);
        assert_eq!(String::from_utf16_lossy(&block), "A=1\0b=2\0\0");
        let none: &[(&str, &str)] = &[];
        assert_eq!(environment_block(none), [0, 0]);
    }
}
