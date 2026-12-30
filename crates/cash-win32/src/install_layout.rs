//! How this `cash.exe` was put on the machine, told by where it is.
//!
//! The three channels, Scoop's install, the installer's, or a portable copy unpacked
//! from the release zip, are told apart by their paths alone, so that the installer and the
//! shell agree. Scoop keeps every app under `scoop\apps\<name>\`, and only Scoop should
//! upgrade or remove what it put there. The installer copies a release into
//! `<root>\<version>\` and points a `current` junction beside the version directory at it;
//! `cash --update` moves the junction on. A `cash.exe` in neither layout is portable: the
//! zip's, or a build in a `target` directory.

use std::path::{Path, PathBuf};

/// Whether `exe` is under a `scoop\apps\` directory: Scoop's install, which only Scoop
/// should upgrade or remove.
#[must_use]
pub fn installed_by_scoop(exe: &Path) -> bool {
    exe.to_string_lossy()
        .replace('/', "\\")
        .to_lowercase()
        .contains("\\scoop\\apps\\")
}

/// The installer's layout around an exe: `<root>\<version>\cash.exe` with a `current`
/// junction beside the version directory.
pub struct Layout {
    /// The install directory.
    pub root: PathBuf,
    /// The directory the exe is in.
    pub version_dir: PathBuf,
    /// The `current` junction.
    pub current: PathBuf,
}

/// The layout `exe` is in, if it is in one; `is_junction` says whether a path is a
/// junction, so the tests can decide.
#[must_use]
pub fn layout(exe: &Path, is_junction: impl Fn(&Path) -> bool) -> Option<Layout> {
    let version_dir = exe.parent()?;
    let root = version_dir.parent()?;
    let current = root.join("current");
    (version_dir.file_name().is_some() && is_junction(&current)).then(|| Layout {
        root: root.to_path_buf(),
        version_dir: version_dir.to_path_buf(),
        current,
    })
}

/// The directory beside `cash.exe` that holds it by the names `bash.exe` and `sh.exe`, as
/// `cash --agent-bash` makes it.
const SHELLS_DIRECTORY: &str = "agent";

/// The names of cash in its shells directory, `bash.exe` first: an older cash made it alone.
pub const SHELL_NAMES: [&str; 2] = ["bash.exe", "sh.exe"];

/// The directory `cash.exe` is in, `exe` being it or one of the links in its shells
/// directory, which is what a cash started as `agent\bash.exe` runs from.
#[must_use]
pub fn own_directory(exe: &Path) -> Option<&Path> {
    let directory = exe.parent()?;
    let is_link = exe.file_name().is_some_and(|name| {
        SHELL_NAMES
            .iter()
            .any(|shell| name.eq_ignore_ascii_case(shell))
    }) && directory
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(SHELLS_DIRECTORY));
    if is_link {
        directory.parent()
    } else {
        Some(directory)
    }
}

/// The shells directory beside this `cash.exe`, there or not.
#[must_use]
pub fn own_shells_directory(exe: &Path) -> Option<PathBuf> {
    Some(own_directory(exe)?.join(SHELLS_DIRECTORY))
}

/// The shells directory as other programs should name it, there or not.
///
/// Through the `current` junction of Scoop's install or the installer's, which the next
/// version's takes over; the one beside this `cash.exe` otherwise.
#[must_use]
pub fn stable_shells_directory(exe: &Path) -> Option<PathBuf> {
    let own = own_directory(exe)?;
    let base = layout(&own.join("cash.exe"), crate::junction::is_junction)
        .map_or_else(|| own.to_path_buf(), |layout| layout.current);
    Some(base.join(SHELLS_DIRECTORY))
}

/// The directory cash puts first on `PATH`: [`stable_shells_directory`], where the one
/// beside this `cash.exe` holds a `bash.exe`. Every cash asks as it starts, so one that has
/// none costs one look at the disk.
#[must_use]
pub fn shells_directory(exe: &Path) -> Option<PathBuf> {
    own_shells_directory(exe)?
        .join(SHELL_NAMES[0])
        .is_file()
        .then(|| stable_shells_directory(exe))?
}

/// Whether `exe` was put where it is by neither Scoop nor the installer: unpacked from
/// the zip, or built here. Looks at the disk for the installer's junction.
#[must_use]
pub fn is_portable(exe: &Path) -> bool {
    !installed_by_scoop(exe) && layout(exe, crate::junction::is_junction).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_needs_a_current_junction_beside_the_version_directory() {
        let junction = Path::new(r"C:\Users\me\AppData\Local\Programs\cash\current");
        let is_junction = |path: &Path| path == junction;
        let found = layout(
            Path::new(r"C:\Users\me\AppData\Local\Programs\cash\1.5.0\cash.exe"),
            is_junction,
        )
        .unwrap();
        assert_eq!(
            found.root,
            Path::new(r"C:\Users\me\AppData\Local\Programs\cash")
        );
        assert_eq!(
            found.version_dir.file_name().unwrap().to_str(),
            Some("1.5.0")
        );
        assert_eq!(found.current, junction);
        // A plain zip, or a cargo build: no junction beside it.
        assert!(layout(Path::new(r"C:\tools\cash\cash.exe"), is_junction).is_none());
        assert!(layout(Path::new(r"D:\src\cash\target\debug\cash.exe"), is_junction).is_none());
    }

    #[test]
    fn the_shells_directory_is_named_through_current_and_only_when_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cash");
        let version = root.join("1.5.0");
        let shells = version.join("agent");
        std::fs::create_dir_all(&shells).unwrap();
        let exe = version.join("cash.exe");
        assert_eq!(shells_directory(&exe), None);

        std::fs::write(shells.join("bash.exe"), "MZ").unwrap();
        assert_eq!(shells_directory(&exe), Some(shells.clone()));
        // Started by one of its links, it is in the directory already.
        for link in ["bash.exe", "SH.EXE"] {
            assert_eq!(shells_directory(&shells.join(link)), Some(shells.clone()));
        }

        let current = root.join("current");
        crate::junction::point(&current, &version).unwrap();
        for exe in [
            exe,
            shells.join("bash.exe"),
            current.join("cash.exe"),
            current.join("agent").join("sh.exe"),
        ] {
            assert_eq!(shells_directory(&exe), Some(current.join("agent")));
        }
    }

    #[test]
    fn a_cash_unpacked_into_a_directory_named_agent_is_no_link() {
        let exe = Path::new(r"C:\agent\cash.exe");
        assert_eq!(own_directory(exe), Some(Path::new(r"C:\agent")));
    }

    #[test]
    fn scoops_install_is_told_by_its_path() {
        assert!(installed_by_scoop(Path::new(
            r"C:\Users\me\scoop\apps\cash\1.5.0\cash.exe"
        )));
        assert!(installed_by_scoop(Path::new(
            "C:/ProgramData/scoop/apps/cash/current/cash.exe"
        )));
        assert!(!installed_by_scoop(Path::new(
            r"C:\Users\me\AppData\Local\Programs\cash\1.5.0\cash.exe"
        )));
    }

    #[test]
    fn a_copy_in_a_plain_directory_is_portable_and_one_beside_a_junction_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("unpacked").join("cash.exe");
        std::fs::create_dir_all(plain.parent().unwrap()).unwrap();
        std::fs::write(&plain, "MZ").unwrap();
        assert!(is_portable(&plain));
        assert!(!is_portable(
            &dir.path()
                .join("scoop")
                .join("apps")
                .join("cash")
                .join("cash.exe")
        ));

        let root = dir.path().join("Programs").join("cash");
        let version = root.join("1.5.0");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(version.join("cash.exe"), "MZ").unwrap();
        crate::junction::point(&root.join("current"), &version).unwrap();
        assert!(!is_portable(&version.join("cash.exe")));
    }
}
