//! The file systems `df` lists, and what each says of itself.
//!
//! Windows has no call that asks a drive with a time limit: `GetVolumeInformationW` and
//! `GetDiskFreeSpaceExW` on a drive with a damaged disk in it, a floppy or a scratched
//! DVD, come back once its driver has given up on it, minutes later. uucore's `df` asked
//! every drive so, one after the other, before it looked at what it was asked for, so
//! `df C:/` hung on the floppy in A: too. Here the list ([`mounts`]) comes from calls that
//! read no disk, and a drive is asked on its own: [`ask`] waits for it, [`ask_all`] asks
//! all at once and leaves out those that have not answered in time.
//!
//! A thread for each drive is not enough for that. Windows does not end a process while a
//! thread of it waits inside a driver that cannot be interrupted, so a `df` that asked the
//! floppy itself would print its table and then hang at its exit, and the shell with it. A
//! drive whose disk can go bad is asked by a process of its own, the helper: this exe as
//! `df` again, with `CASH_DF_ASK_DRIVE` naming the drive, whose answer is one line on its
//! standard output. It holds nothing of `df`'s
//! (`crate::spawn::spawn_detached_answering`), so `df` leaves it behind when it is late.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read as _, Write as _};
use std::os::windows::ffi::OsStringExt as _;
use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE, MAX_PATH, NO_ERROR,
};
use windows_sys::Win32::System::WindowsProgramming::{
    DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_UNKNOWN,
};

use crate::sysinfo::DiskSpace;
use crate::wide::to_wide_nul;

/// Makes this process the helper: the drive to ask, by its root. `df` sets it for the
/// helper alone; no user has a reason to.
const ASK_VAR: &str = "CASH_DF_ASK_DRIVE";

/// The drives `df` finds, instead of the machine's: for the tests, which must not ask a
/// drive in trouble, or have one. Entries are separated by `;`:
///
/// - `C:\`: a real drive, asked as a fixed one is;
/// - `helper=C:\`: a real drive, asked by a helper as a removable one is;
/// - `stuck=Q:\`: a removable drive that does not answer: asking it takes a minute;
/// - `wait=SECONDS`: how long to wait, for a test that is not about the wait.
pub const DRIVES_VAR: &str = "CASH_DF_DRIVES";

/// How long [`ask_all`] waits, for all drives together.
const WAIT: Duration = Duration::from_secs(2);

/// How long a `stuck=` drive of [`DRIVES_VAR`] takes to answer.
const STUCK_FOR: Duration = Duration::from_secs(60);

/// A file system, as the list has it: nothing here was read from its disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// Where it is mounted, with a separator at the end: `C:\`, `C:\mount\`,
    /// `\\server\share\`.
    pub root: OsString,
    /// Whether it is another machine's.
    pub remote: bool,
    /// What it is mounted from: the share of a mapped drive, or else the root itself.
    pub source: String,
    /// Whether its disk can go bad in the drive, so that a helper asks it.
    by_helper: bool,
}

/// What a file system said of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// Its serial number and the name of its kind, `NTFS`; `None` when Windows cannot say.
    pub volume: Option<(u32, String)>,
    /// Its size; `None` when Windows cannot say, as with no disk in the drive.
    pub space: Option<Space>,
}

/// The size of a file system, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    /// The unit space is given out in.
    pub cluster: u64,
    /// All of it.
    pub total: u64,
    /// What is free.
    pub free: u64,
    /// What is free to this user: a quota can make it less.
    pub available: u64,
}

impl Mount {
    /// The file system mounted at `root`, which ends in a separator.
    #[must_use]
    pub fn at(root: OsString) -> Self {
        let kind = drive_type(&root);
        Self::of_type(root, kind)
    }

    /// The file system mounted at `root`, on a drive of the type `kind`.
    fn of_type(root: OsString, kind: u32) -> Self {
        let remote = kind == DRIVE_REMOTE;
        let source = remote
            .then(|| remote_name(&root))
            .flatten()
            .unwrap_or_else(|| root.to_string_lossy().into_owned());
        Self {
            root,
            remote,
            source,
            // A removable drive, a disc's, and one Windows does not know.
            by_helper: !matches!(kind, DRIVE_FIXED | DRIVE_REMOTE | DRIVE_RAMDISK),
        }
    }
}

/// Every mount path of every volume, then the drive letters that are no volume's: mapped
/// network drives and `subst` drives. No disk is read for it.
///
/// # Errors
///
/// Windows does not list its volumes.
pub fn mounts() -> io::Result<Vec<Mount>> {
    if let Some(drives) = test_drives() {
        return Ok(drives
            .filter_map(|(kind, root)| {
                let kind = match kind {
                    "" => DRIVE_FIXED,
                    "helper" | "stuck" => DRIVE_UNKNOWN,
                    _ => return None,
                };
                Some(Mount::of_type(root.into(), kind))
            })
            .collect());
    }
    let mut mounts: Vec<Mount> = Vec::new();
    for volume in volume_names()? {
        let paths = volume_mount_paths(&volume).unwrap_or_default();
        // The type of a letter is known without its disk; that of a directory a volume is
        // mounted at is not, so it is its letter's, and unknown without one.
        let kind = paths
            .iter()
            .find(|path| path.len() == r"C:\".len())
            .map_or(DRIVE_UNKNOWN, |letter| drive_type(letter));
        mounts.extend(paths.into_iter().map(|path| Mount::of_type(path, kind)));
    }
    for letter in crate::sysinfo::logical_drives() {
        let root = OsString::from(format!("{letter}\\"));
        if !mounts.iter().any(|mount| mount.root == root) {
            mounts.push(Mount::at(root));
        }
    }
    Ok(mounts)
}

/// Asks the file system mounted at `root`, however long it takes.
#[must_use]
pub fn ask(root: &OsStr) -> Answer {
    if test_drives()
        .is_some_and(|mut drives| drives.any(|(kind, name)| kind == "stuck" && root == name))
    {
        std::thread::sleep(STUCK_FOR);
    }
    // A drive with no disk in it fails, instead of asking for one in a message box.
    let _quiet = crate::sysinfo::fail_critical_errors_on_this_thread();
    let space = crate::sysinfo::disk_space(Path::new(root)).map(
        |DiskSpace {
             total,
             free,
             available,
         }| Space {
            cluster: cluster_size(root).unwrap_or(1).max(1),
            total,
            free,
            available,
        },
    );
    Answer {
        // Not asked again when it failed: a bad disk takes its time over each question.
        volume: space.and_then(|_| volume_information(root)),
        space,
    }
}

/// Asks every one of `mounts` at the same time, and waits two seconds in all, no longer
/// once all have answered: `None` for one that has not.
#[must_use]
pub fn ask_all(mounts: &[Mount]) -> Vec<Option<Answer>> {
    let wait = test_drives()
        .and_then(|mut drives| {
            let (_, seconds) = drives.find(|(kind, _)| *kind == "wait")?;
            seconds.parse().ok().map(Duration::from_secs)
        })
        .unwrap_or(WAIT);
    crate::sysinfo::ask_within(mounts, wait, |mount: &Mount| {
        if mount.by_helper {
            // Without a helper the drive is not asked, and counts as not answering.
            ask_by_helper(&mount.root)
        } else {
            Some(ask(&mount.root))
        }
    })
    .into_iter()
    .map(Option::flatten)
    .collect()
}

/// Answers and returns true when this process is the helper another `df` started: the
/// caller has nothing more to do.
#[must_use]
pub fn answered_as_helper() -> bool {
    let Some(root) = std::env::var_os(ASK_VAR) else {
        return false;
    };
    let line = ask(&root).to_line();
    // The `df` that asked may be gone, and then nobody reads the answer.
    let _ = io::stdout().write_all(line.as_bytes());
    true
}

/// Has a helper ask the file system at `root`: `None` when none could be started, or it
/// ended without an answer.
fn ask_by_helper(root: &OsStr) -> Option<Answer> {
    let own = std::env::current_exe().ok()?;
    let command = crate::cmd::build_command_line(
        &own.to_string_lossy(),
        &["--invoke-bundled".to_owned(), "df".to_owned()],
    );
    let mut env: Vec<(String, String)> = std::env::vars_os()
        .filter(|(name, _)| name != ASK_VAR)
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    env.push((ASK_VAR.to_owned(), root.to_string_lossy().into_owned()));
    // In Windows' own directory, so that a helper left behind holds no directory of the
    // user's.
    let answer =
        crate::spawn::spawn_detached_answering(&command, crate::fs::windows_directory(), &env)
            .ok()?;
    let mut line = String::new();
    answer.take(4096).read_to_string(&mut line).ok()?;
    Answer::from_line(&line)
}

impl Answer {
    /// The answer as the helper writes it: the serial number, the sizes and the kind,
    /// separated by tabs, `-` for what is not known, and a newline at the end.
    fn to_line(&self) -> String {
        let (serial, name) = self.volume.as_ref().map_or_else(
            || (String::from("-"), ""),
            |(serial, name)| (serial.to_string(), name),
        );
        let space = self.space.map_or_else(
            || String::from("-\t-\t-\t-"),
            |space| {
                format!(
                    "{}\t{}\t{}\t{}",
                    space.cluster, space.total, space.free, space.available
                )
            },
        );
        format!("{serial}\t{space}\t{name}\n")
    }

    /// The answer in `line`; `None` when it is not a whole one.
    fn from_line(line: &str) -> Option<Self> {
        let mut fields = line.strip_suffix('\n')?.splitn(6, '\t');
        let serial = fields.next()?;
        let mut sizes = [0u64; 4];
        let mut known = true;
        for size in &mut sizes {
            match fields.next()? {
                "-" => known = false,
                number => *size = number.parse().ok()?,
            }
        }
        let name = fields.next()?;
        let volume = match serial {
            "-" => None,
            number => Some((number.parse().ok()?, name.to_owned())),
        };
        let [cluster, total, free, available] = sizes;
        Some(Self {
            volume,
            space: known.then_some(Space {
                cluster,
                total,
                free,
                available,
            }),
        })
    }
}

/// The entries of [`DRIVES_VAR`], each with what stands before its `=`, or nothing.
fn test_drives() -> Option<impl Iterator<Item = (&'static str, &'static str)>> {
    static DRIVES: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let drives = DRIVES
        .get_or_init(|| std::env::var(DRIVES_VAR).ok())
        .as_deref()?;
    Some(
        drives
            .split(';')
            .map(|entry| entry.split_once('=').unwrap_or(("", entry))),
    )
}

/// The length of a buffer for a path or a name of Windows'.
const BUFFER: usize = MAX_PATH as usize + 1;

/// The length of `buffer` as Windows takes it.
fn length(buffer: &[u16]) -> u32 {
    u32::try_from(buffer.len()).unwrap_or(u32::MAX)
}

/// The text in `buffer`, up to its null.
fn text(buffer: &[u16]) -> String {
    let units = buffer.split(|&unit| unit == 0).next().unwrap_or_default();
    String::from_utf16_lossy(units)
}

/// The `\\?\Volume{...}\` name of every volume.
fn volume_names() -> io::Result<Vec<String>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
    };

    /// A search for volumes, closed when dropped.
    struct Search(HANDLE);

    impl Drop for Search {
        fn drop(&mut self) {
            // SAFETY: the handle came from `FindFirstVolumeW` and is closed once.
            unsafe { FindVolumeClose(self.0) };
        }
    }

    let mut name = [0u16; BUFFER];
    // SAFETY: `name` is a live buffer of the length given.
    let search = unsafe { FindFirstVolumeW(name.as_mut_ptr(), length(&name)) };
    if search == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let search = Search(search);
    let mut volumes = vec![text(&name)];
    loop {
        // SAFETY: the search is open, and `name` is a live buffer of the length given.
        if unsafe { FindNextVolumeW(search.0, name.as_mut_ptr(), length(&name)) } == 0 {
            let error = io::Error::last_os_error();
            return if is(&error, ERROR_NO_MORE_FILES) {
                Ok(volumes)
            } else {
                Err(error)
            };
        }
        volumes.push(text(&name));
    }
}

/// Whether `error` is Windows' error `code`.
fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error().map(i32::cast_unsigned) == Some(code)
}

/// The drive letters and the directories `volume` is mounted at, each with a `\` at the
/// end.
fn volume_mount_paths(volume: &str) -> io::Result<Vec<OsString>> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNamesForVolumeNameW;

    let volume = to_wide_nul(volume);
    let mut paths = vec![0u16; BUFFER];
    loop {
        let mut written = 0;
        // SAFETY: `volume` is null-terminated, `paths` is a live buffer of the length
        // given, and `written` a live out-parameter.
        let ok = unsafe {
            GetVolumePathNamesForVolumeNameW(
                volume.as_ptr(),
                paths.as_mut_ptr(),
                length(&paths),
                &raw mut written,
            )
        };
        if ok != 0 {
            return Ok(paths
                .get(..written as usize)
                .unwrap_or_default()
                .split(|&unit| unit == 0)
                .filter(|path| !path.is_empty())
                .map(OsString::from_wide)
                .collect());
        }
        let error = io::Error::last_os_error();
        if !is(&error, ERROR_MORE_DATA) || written as usize <= paths.len() {
            return Err(error);
        }
        paths.resize(written as usize, 0);
    }
}

/// The type of the drive `root` is the root of, as `GetDriveTypeW` numbers them.
fn drive_type(root: &OsStr) -> u32 {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    let root = to_wide_nul(root);
    // SAFETY: `root` is null-terminated.
    unsafe { GetDriveTypeW(root.as_ptr()) }
}

/// The share the drive letter of `root` is mapped to, `\\server\share`.
fn remote_name(root: &OsStr) -> Option<String> {
    use windows_sys::Win32::NetworkManagement::WNet::WNetGetConnectionW;

    // `X:` alone: with a separator the call refuses it.
    let letter: String = root.to_string_lossy().chars().take(2).collect();
    let letter = to_wide_nul(letter);
    let mut name = [0u16; BUFFER];
    let mut size = length(&name);
    // SAFETY: `letter` is null-terminated, and `name` is a live buffer of `size` units.
    let status = unsafe { WNetGetConnectionW(letter.as_ptr(), name.as_mut_ptr(), &raw mut size) };
    (status == NO_ERROR).then(|| text(&name))
}

/// The serial number and the kind of the volume at `root`.
fn volume_information(root: &OsStr) -> Option<(u32, String)> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

    let root = to_wide_nul(root);
    let mut serial = 0;
    let mut name = [0u16; BUFFER];
    // SAFETY: `root` is null-terminated; `serial` and `name` are live, the length given is
    // the buffer's, and every other out-parameter may be null.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            &raw mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            length(&name),
        )
    };
    (ok != 0).then(|| (serial, text(&name)))
}

/// The bytes in a cluster of the volume at `root`.
fn cluster_size(root: &OsStr) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceW;

    let root = to_wide_nul(root);
    let mut sectors = 0;
    let mut bytes = 0;
    // SAFETY: `root` is null-terminated, the two out-parameters are live, and the others
    // may be null.
    let ok = unsafe {
        GetDiskFreeSpaceW(
            root.as_ptr(),
            &raw mut sectors,
            &raw mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then(|| u64::from(sectors) * u64::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_root() -> OsString {
        crate::fs::system_drive_root().into_os_string()
    }

    #[test]
    fn the_list_has_the_system_drive_asked_without_a_helper() {
        // The list reads no disk, so a drive in trouble is not touched by this.
        let mounts = mounts().unwrap();
        assert!(
            mounts
                .iter()
                .all(|mount| mount.root.to_string_lossy().ends_with('\\'))
        );
        let root = system_root();
        let system = mounts.iter().find(|mount| mount.root == root).unwrap();
        assert!(!system.remote && !system.by_helper, "{system:?}");
        assert_eq!(system.source, root.to_string_lossy());
    }

    #[test]
    fn a_drive_whose_disk_can_go_bad_is_asked_by_a_helper() {
        use windows_sys::Win32::System::WindowsProgramming::{
            DRIVE_CDROM, DRIVE_NO_ROOT_DIR, DRIVE_REMOVABLE,
        };

        let by_helper = |kind| Mount::of_type("Q:\\".into(), kind).by_helper;
        for kind in [
            DRIVE_REMOVABLE,
            DRIVE_CDROM,
            DRIVE_UNKNOWN,
            DRIVE_NO_ROOT_DIR,
        ] {
            assert!(by_helper(kind), "{kind}");
        }
        for kind in [DRIVE_FIXED, DRIVE_REMOTE, DRIVE_RAMDISK] {
            assert!(!by_helper(kind), "{kind}");
        }
    }

    #[test]
    fn the_system_drive_answers() {
        let answer = ask(&system_root());
        let (_, name) = answer.volume.unwrap();
        assert_ne!(name, "");
        let space = answer.space.unwrap();
        assert!(
            space.cluster >= 512 && space.total >= space.free,
            "{space:?}"
        );
    }

    #[test]
    fn an_answer_goes_through_the_helpers_line_whole_or_not_at_all() {
        let space = Space {
            cluster: 4096,
            total: 10,
            free: 5,
            available: 4,
        };
        for answer in [
            Answer {
                volume: Some((7, "NTFS".to_owned())),
                space: Some(space),
            },
            Answer {
                volume: None,
                space: Some(space),
            },
            Answer {
                volume: None,
                space: None,
            },
        ] {
            let line = answer.to_line();
            assert_eq!(Answer::from_line(&line), Some(answer));
            // One cut off, as by a helper that was ended, is no answer.
            assert_eq!(Answer::from_line(line.trim_end_matches('\n')), None);
        }
        assert_eq!(Answer::from_line(""), None);
        assert_eq!(Answer::from_line("an error\n"), None);
    }
}
