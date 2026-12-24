//! Path model — **D3**, **D7**, **D29**.
//!
//! Two operations, deliberately separated because they are two different questions:
//!
//! - [`accept`] — take any spelling a script or a Windows tool might produce and work out
//!   what it means. `C:/foo`, `C:\foo`, `/c/foo`, `/tmp`, `/dev/null` all land here.
//! - [`render`] — produce cash's one canonical spelling, `C:/foo`. Forward slashes,
//!   always, because rendered paths usually become arguments to native `.exe` files.
//!
//! The asymmetry is the point: cash accepts everything and emits one thing. A path longer
//! than `MAX_PATH` reaches the filesystem in its `\\?\` form through the standard library,
//! which adds the prefix itself (D29); [`process_directory`] handles the one place that
//! form cannot go, a new program's working directory.

use std::path::{Path, PathBuf};

/// What a path-shaped string actually refers to.
///
/// `/dev/null` and friends are not files, so [`accept`] cannot honestly return a
/// `PathBuf` for them. D7 requires them to work; D28/D29 mean they cannot be reached by
/// ordinary path resolution, because the `\\?\` prefix would turn `NUL` into a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An ordinary filesystem path.
    Path(PathBuf),
    /// `/dev/null` — the null device, reached as `\\.\NUL` (D7's carve-out from D29).
    Null,
    /// `/dev/stdin`.
    Stdin,
    /// `/dev/stdout`.
    Stdout,
    /// `/dev/stderr`.
    Stderr,
    /// `/dev/fd/N`.
    Fd(u32),
}

/// Interpret any accepted path spelling.
///
/// Accepts, per D3:
/// - `C:/foo` — the canonical form
/// - `C:\foo` — as pasted from Explorer, or emitted by a native tool
/// - `/c/foo` — the Unix compat spelling
/// - `/tmp`, `/dev/null`, `/dev/stdout`, `/dev/fd/3`
/// - UNC, in either slash direction
/// - relative paths, left relative
#[must_use]
pub fn accept(input: &str) -> Target {
    match device_target(input) {
        Some(target) => target,
        None => Target::Path(accept_path(input)),
    }
}

/// The `/dev/*` mappings that D7 keeps always on.
///
/// A device is named by the spelling alone, so the name has to be rooted at `/`:
/// `dev/null` is a file in a directory called `dev`, and so is `C:/dev/null`. What a
/// filesystem would read as the same name is accepted as that name — `/dev//null`,
/// `/dev/./null`, either separator (D3) — because `"$dir/null"` with `dir=/dev/` writes
/// the first. `//dev/null` is not: two leading slashes are a UNC path.
fn device_target(input: &str) -> Option<Target> {
    let unified = input.replace('\\', "/");
    if unified.starts_with("//") && !unified.starts_with("///") {
        return None;
    }

    let mut segments = unified
        .strip_prefix('/')?
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".");
    if segments.next()? != "dev" {
        return None;
    }

    match (segments.next()?, segments.next(), segments.next()) {
        ("null", None, _) => Some(Target::Null),
        ("stdin", None, _) => Some(Target::Stdin),
        ("stdout", None, _) => Some(Target::Stdout),
        ("stderr", None, _) => Some(Target::Stderr),
        // Digits only: `parse` on its own takes `+3` for a number.
        ("fd", Some(number), None) if number.bytes().all(|b| b.is_ascii_digit()) => {
            number.parse().ok().map(Target::Fd)
        }
        _ => None,
    }
}

/// The directory for the shell's temporary files.
///
/// The first of `TMP`, `TEMP` and `TMPDIR` that names a directory, read as cash reads any
/// path (`/c/work/tmp` and `/tmp` as well as `C:\work\tmp`), else what Windows gives,
/// else the Windows directory's `Temp`. Rust's `std::env::temp_dir` asks `GetTempPath`,
/// which hands `TMP` back as it stands: a script's `export TMP=/c/work/tmp` reached the
/// cash processes it started, and their here-strings were made under `C:\c\work\tmp`
/// and failed (pyenv-virtualenv's suite, 2026-10-31). `TMP` comes first, as Windows'
/// own temporary files take it; `TMPDIR` serves a script that set only that.
#[must_use]
pub fn temp_dir() -> PathBuf {
    let named = ["TMP", "TEMP", "TMPDIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|value| accept_path(&value.to_string_lossy()))
        .find(|path| path.is_dir());
    if let Some(path) = named {
        return path;
    }
    let standard = std::env::temp_dir();
    if standard.is_dir() {
        return standard;
    }
    crate::fs::windows_directory().join("Temp")
}

/// Interpret a path-shaped string that is not a device.
#[must_use]
pub fn accept_path(input: &str) -> PathBuf {
    // Normalise separators first: every accepted spelling uses one or the other, and
    // Windows treats them interchangeably outside the `\\?\` namespace.
    let unified: String = input.replace('\\', "/");

    // UNC: //server/share
    if unified.starts_with("//") && !unified.starts_with("///") {
        return PathBuf::from(unified.replace('/', "\\"));
    }

    // Unix drive spelling: /c/Users -> C:/Users
    if let Some(rest) = unified.strip_prefix('/')
        && let Some(drive) = rest.as_bytes().first().copied()
        && drive.is_ascii_alphabetic()
    {
        let after = rest.get(1..).unwrap_or_default();
        if after.is_empty() || after.starts_with('/') {
            let letter = (drive as char).to_ascii_uppercase();
            return PathBuf::from(format!(
                "{letter}:{}",
                if after.is_empty() { "/" } else { after }
            ));
        }
    }

    // /tmp -> the user's temp directory. A compat mapping, not a real mount.
    if unified == "/tmp" || unified.starts_with("/tmp/") {
        // Without either variable, the Windows directory's, on whichever drive it is.
        let base = std::env::var("TEMP")
            .or_else(|_| std::env::var("TMP"))
            .unwrap_or_else(|_| render(&crate::fs::windows_directory().join("Temp")));
        let base = base.replace('\\', "/");
        let rest = unified.strip_prefix("/tmp").unwrap_or("");
        return PathBuf::from(format!("{}{rest}", base.trim_end_matches('/')));
    }

    PathBuf::from(unified)
}

/// Render a path in cash's canonical spelling: `C:/foo/bar`.
///
/// This is what `pwd` prints and what `$PWD` holds (D3). Never backslashes.
#[must_use]
pub fn render(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");

    // Strip the extended-length prefix if one survived this far; it is an internal
    // detail and must never be rendered to a script.
    let text = if let Some(rest) = text.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = text.strip_prefix("//?/") {
        rest.to_string()
    } else {
        text
    };

    // Uppercase the drive letter so `c:/foo` and `C:/foo` render identically — D3 says
    // one canonical form, and path comparison depends on it.
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let mut out = String::with_capacity(text.len());
        out.push(bytes[0].to_ascii_uppercase() as char);
        out.push_str(text.get(1..).unwrap_or_default());
        return out;
    }

    text
}

/// cash's own executable, rendered, with `/` appended: the prefix of every virtual path.
fn own_prefix() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("{}/", render(&exe)))
}

/// The path `which` prints for a command cash carries itself: cash's own executable
/// with the name appended, `C:/…/cash.exe/ls` (ROADMAP item 12).
///
/// No file can live there — `cash.exe` is a file, not a directory — so the path never
/// names anything else, and it says which cash runs the command. It is one word, so a
/// script's `LS=$(which ls); "$LS" -la` works: cash recognises the path when it is run
/// ([`virtual_tool`]). Programs outside cash cannot run it; nothing without a file on
/// disk could offer them that.
pub fn virtual_path(name: &str) -> Option<String> {
    own_prefix().map(|prefix| format!("{prefix}{name}"))
}

/// The command a [`virtual_path`] stands for, when `spelled` is one: cash's own
/// executable, in any accepted spelling, followed by a single name.
pub fn virtual_tool(spelled: &str) -> Option<String> {
    if !spelled.contains(['/', '\\']) {
        return None;
    }
    let prefix = own_prefix()?;
    let rendered = render(&accept_path(spelled));
    let head = rendered.get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(&prefix) {
        return None;
    }
    let name = rendered.get(prefix.len()..)?;
    (!name.is_empty() && !name.contains('/')).then(|| name.to_owned())
}

/// The Unix system tool's path for the command `name`, `/usr/bin/rm` for `rm`.
///
/// [`system_tool`] reads it back as the command; Git Bash prints it for its own program,
/// and `type -P` so gives a command cash carries.
#[must_use]
pub fn system_tool_path(name: &str) -> String {
    format!("/usr/bin/{name}")
}

/// The command a Unix system tool's path names, `rm` for `/bin/rm` or `/usr/bin/rm`, when
/// no file answers to it there, with or without an extension of `extensions` (`PATHEXT`).
///
/// A script written for Unix runs the system's own tools so, and Windows has no such
/// directory: bashmarks deletes a bookmark with `/bin/mv` and `/bin/rm`. A file that is
/// there is run.
pub fn system_tool(spelled: &str, extensions: &[String]) -> Option<String> {
    let name = spelled
        .strip_prefix("/usr/bin/")
        .or_else(|| spelled.strip_prefix("/bin/"))?;
    if name.is_empty() || name.contains(['/', '\\']) {
        return None;
    }
    let file = accept_path(spelled);
    let there = file.exists()
        || extensions.iter().any(|extension| {
            let mut with = file.clone().into_os_string();
            with.push(extension);
            Path::new(&with).exists()
        });
    (!there).then(|| name.to_owned())
}

/// `cash -c '"$0" "$@"' TOOL`, to which the caller adds the arguments.
///
/// A process that runs the command `tool` names as cash would if it were typed, for a
/// [`virtual_path`] run where a process is needed (`exec`, `xargs`, `find -exec`).
pub fn reentry_command(tool: &str) -> std::process::Command {
    let own = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cash.exe"));
    let mut command = std::process::Command::new(own);
    command.args(["-c", "\"$0\" \"$@\"", tool]);
    command
}

/// The longest working directory a process can be started in.
///
/// `MAX_PATH` less the backslash Windows appends and the terminating NUL
/// (`SetCurrentDirectoryW`). Long-path support does not lift it for a new process.
pub const MAX_PROCESS_DIRECTORY: usize = 258;

/// The directory to start a program in for the shell's working directory `dir`.
///
/// Windows starts no process in a directory whose path is longer than
/// [`MAX_PROCESS_DIRECTORY`], long-path support or not, and says only "The directory name is
/// invalid", which reached the user as `C:\…\cash.exe: Not a directory` for every
/// program, cash's bundled tools included. Such a directory is given by its 8.3 short name
/// (`C:\…\CASH-L~2\AAAAAA~1`), which Windows keeps on most volumes and which usually
/// fits; the program sees that spelling as its working directory, and relative paths
/// mean what they meant. Where there is none short enough, the error says why (the user,
/// 2026-10-04).
///
/// # Errors
///
/// The directory is too long and has no short name that fits.
pub fn process_directory(dir: &Path) -> std::io::Result<PathBuf> {
    let text = dir.to_string_lossy();
    let plain = text
        .strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .replace('/', "\\");
    let length = plain.encode_utf16().count();
    if length <= MAX_PROCESS_DIRECTORY {
        return Ok(dir.to_path_buf());
    }
    if let Some(short) = short_name(&plain)
        && short.encode_utf16().count() <= MAX_PROCESS_DIRECTORY
    {
        return Ok(PathBuf::from(short));
    }
    Err(std::io::Error::other(format!(
        "the working directory is too long for Windows to start a program in \
         ({length} characters, the limit is {MAX_PROCESS_DIRECTORY}), and it has no short \
         name that fits"
    )))
}

/// `dir`, or the nearest directory above it that still exists, for a program to start
/// in.
///
/// Windows cannot start a program in a directory that was deleted: `CreateProcess` fails
/// with `ERROR_DIRECTORY`, "Not a directory", where Linux lets a child inherit the
/// deleted directory. A script that removes its own temporary directory from inside it,
/// as a bats teardown does, then starts programs again, as it does under Git Bash; what
/// is started sees the nearest parent as its directory (found 2026-10-31, basher's bats
/// suite in the corpus: every test ended with status 126, and bats ran it again).
#[must_use]
pub fn nearest_existing(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|ancestor| ancestor.is_dir())
        .map_or_else(|| dir.to_path_buf(), Path::to_path_buf)
}

/// The 8.3 short form of the directory `plain` (backslashes, no `\\?\`), without `\\?\`.
#[must_use]
pub fn short_name(plain: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    // A path this long reaches the API only in its extended form.
    let long = if let Some(unc) = plain.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{plain}")
    };
    let wide = crate::wide::to_wide_nul(&long);
    // SAFETY: a null buffer of length 0 asks for the length needed, NUL included.
    let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: `buffer` holds `needed` units, the length the call above asked for.
    let written = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return None;
    }
    let short = String::from_utf16_lossy(&buffer[..written as usize]);
    Some(if let Some(unc) = short.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        short.strip_prefix(r"\\?\").unwrap_or(&short).to_owned()
    })
}

/// The long form of `path` when it has an 8.3 short name in it (`C:\Users\RUNNER~1\…`),
/// spelled as given otherwise; `None` when it has none, or names nothing that exists.
#[must_use]
pub fn long_form(path: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

    if !path.as_encoded_bytes().contains(&b'~') {
        return None;
    }
    let wide = crate::wide::to_wide_nul(path);
    // SAFETY: a null buffer of length 0 asks for the length needed, NUL included.
    let needed = unsafe { GetLongPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: `buffer` holds `needed` units, the length the call above asked for.
    let written = unsafe { GetLongPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return None;
    }
    let long = std::ffi::OsString::from_wide(&buffer[..written as usize]);
    (long != path).then_some(long)
}

/// Whether an absolute path is on the network.
///
/// A UNC path (`//server/share`, not the `\\?\C:` and `\\.\` device forms), or one on a
/// mapped network drive. Asking such a path anything can wait on a server, for a long
/// time when it is offline.
#[must_use]
pub fn is_on_network(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = text.strip_prefix("//") {
        return match rest.strip_prefix("?/").or_else(|| rest.strip_prefix("./")) {
            Some(device) => device
                .get(..4)
                .is_some_and(|unc| unc.eq_ignore_ascii_case("UNC/")),
            None => true,
        };
    }
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && crate::sysinfo::is_network_drive(Path::new(&format!("{}:\\", bytes[0] as char)))
}

/// Whether an absolute path is on a removable drive: a floppy, a USB stick, a disc.
///
/// A damaged floppy or a scratched disc holds each question asked of it for minutes
/// while the driver retries the reads.
#[must_use]
pub fn is_on_removable_drive(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && crate::sysinfo::is_removable_drive(Path::new(&format!("{}:\\", bytes[0] as char)))
}

/// The UNC form (`\\server\share\dir`) of a path on a mapped network drive.
///
/// An elevated process can reach that one: drive letters are mapped per logon, and the
/// elevated one has none of the user's. `None` for a path not on a mapped drive.
#[must_use]
pub fn universal_name(path: &Path) -> Option<String> {
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::WNet::{
        UNIVERSAL_NAME_INFO_LEVEL, UNIVERSAL_NAME_INFOW, WNetGetConnectionW, WNetGetUniversalNameW,
    };

    let local = to_backslash(path);
    let wide = crate::wide::to_wide_nul(&local);
    // The structure points into the buffer after it, so the buffer is aligned for a
    // pointer.
    let mut buffer = vec![0u64; 256];
    for _ in 0..2 {
        let mut size = u32::try_from(buffer.len() * 8).unwrap_or(0);
        // SAFETY: the path is NUL-terminated and the buffer holds `size` bytes.
        let status = unsafe {
            WNetGetUniversalNameW(
                wide.as_ptr(),
                UNIVERSAL_NAME_INFO_LEVEL,
                buffer.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        if status == NO_ERROR {
            // SAFETY: on success the buffer starts with a UNIVERSAL_NAME_INFOW whose
            // string lies in the buffer, NUL-terminated.
            let name = unsafe { (*buffer.as_ptr().cast::<UNIVERSAL_NAME_INFOW>()).lpUniversalName };
            if name.is_null() {
                break;
            }
            // SAFETY: as above.
            return Some(unsafe { crate::net::widestring_at(name) });
        }
        if status != ERROR_MORE_DATA {
            break;
        }
        buffer = vec![0u64; (size as usize).div_ceil(8)];
    }

    // Some network providers answer only for the drive: its share, and the rest of the
    // path after it.
    let drive = local.get(..2).filter(|drive| drive.ends_with(':'))?;
    let rest = local.get(2..).unwrap_or_default();
    let drive_wide = crate::wide::to_wide_nul(drive);
    let mut remote = [0u16; 1024];
    let mut length = u32::try_from(remote.len()).unwrap_or(0);
    // SAFETY: the drive is NUL-terminated and `remote` holds `length` characters.
    let status =
        unsafe { WNetGetConnectionW(drive_wide.as_ptr(), remote.as_mut_ptr(), &raw mut length) };
    if status != NO_ERROR {
        return None;
    }
    let end = remote
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(remote.len());
    let share = String::from_utf16_lossy(remote.get(..end)?);
    Some(format!("{}{rest}", share.trim_end_matches('\\')))
}

/// Whether a path is absolute in the Windows sense cash cares about.
///
/// `std::path::Path::is_absolute` agrees for drive paths and UNC, but we also accept the
/// forward-slash spellings that D3 makes canonical.
#[must_use]
pub fn is_absolute(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();

    if text.starts_with("\\\\") || text.starts_with("//") {
        return true;
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// The variable that passes `unixpaths` (D82) to a cash this one starts, as Bash passes
/// `set -o` options through `SHELLOPTS`; a bundled tool run as a process of its own reads it
/// too, to show its paths so.
pub const UNIX_PATHS_VARIABLE: &str = "CASH_UNIXPATHS";

/// `path` as cash shows it to a script: [`render`]'s `C:/dir` (D3), or with `unix_paths`,
/// the option `unixpaths`, [`to_unix`]'s `/c/dir` (D82). Every path shown is spelled here.
#[must_use]
pub fn shown(unix_paths: bool, path: &Path) -> String {
    if unix_paths {
        to_unix(path)
    } else {
        render(path)
    }
}

/// Whether the cash that started this process passed `unixpaths` on.
#[must_use]
pub fn unix_paths_inherited() -> bool {
    std::env::var_os(UNIX_PATHS_VARIABLE).is_some_and(|value| value == "1")
}

/// `name` joined under `directory` in the `/c` spelling, with `.`, `..` and doubled
/// slashes taken out as `cd` takes them; `None` when the result does not start with a
/// slash (`C:/x`, a name under a relative directory).
///
/// `..` at a drive's top (`/c/..`) or at `/` gives `/`; at a share's top
/// (`//server/share/..`) it stays there, as a share has nothing above it. `//` alone is
/// `/`. A `name` that starts with a slash stands alone.
#[must_use]
pub fn unix_join(directory: &str, name: &str) -> Option<String> {
    let path = if name.starts_with(['/', '\\']) {
        name.replace('\\', "/")
    } else {
        format!("{}/{name}", directory.trim_end_matches('/')).replace('\\', "/")
    };
    if !path.starts_with('/') {
        return None;
    }
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let mut root = String::from("/");
    if path.starts_with("//") && !path.starts_with("///") {
        let Some(server) = parts.next() else {
            return Some(root);
        };
        root = match parts.next() {
            Some(share) => format!("//{server}/{share}"),
            None => return Some(format!("//{server}")),
        };
    }
    let mut kept: Vec<&str> = Vec::new();
    for part in parts {
        match part {
            "." => {}
            ".." => {
                kept.pop();
            }
            name => kept.push(name),
        }
    }
    if kept.is_empty() {
        return Some(root);
    }
    let separator = if root.ends_with('/') { "" } else { "/" };
    Some(format!("{root}{separator}{}", kept.join("/")))
}

/// The root of the drive `directory` is on, `D:/` for `D:/src`, or a share's root, in
/// cash's spelling; the drive Windows is on for a path with neither.
#[must_use]
pub fn drive_root(directory: &Path) -> PathBuf {
    match directory.components().next() {
        Some(std::path::Component::Prefix(prefix)) => {
            let prefix = render(Path::new(prefix.as_os_str()));
            PathBuf::from(format!("{}/", prefix.trim_end_matches('/')))
        }
        _ => PathBuf::from(render(&crate::fs::system_drive_root())),
    }
}

/// Convert a path to the Unix compat spelling, `/c/foo`, as Git Bash spells it; a
/// drive's root is `/c`, as Git Bash's `pwd` prints it.
///
/// The inverse of [`accept_path`]'s drive handling. What the `winpath` builtin (D45)
/// emits when asked for Unix form, what `PATH` is shown in (D5), and how the shell shows
/// every path under `unixpaths` (D82, `cash_core::spelling`); D3 renders Windows-style.
#[must_use]
pub fn to_unix(path: &Path) -> String {
    let text = render(path);
    let bytes = text.as_bytes();

    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let letter = (bytes[0] as char).to_ascii_lowercase();
        let rest = text.get(2..).unwrap_or_default();
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        return if rest.is_empty() {
            format!("/{letter}")
        } else {
            format!("/{letter}/{rest}")
        };
    }

    text
}

/// Convert a path to the backslash spelling a DOS-lineage tool may require.
///
/// D4 forbids cash rewriting arguments on its own, so this is the deliberate escape
/// hatch the `winpath` builtin (D45) exposes.
#[must_use]
pub fn to_backslash(path: &Path) -> String {
    render(path).replace('/', "\\")
}

/// Win32 device names that are reserved in the ordinary path namespace (D28).
///
/// Reserved with *any* extension, so `nul.txt` is the device too.
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Whether a path's final component is a reserved Win32 device name (D28).
///
/// Such a path can only be opened as an ordinary file through the `\?\` namespace,
/// which bypasses reserved-name parsing. D28 wants `touch nul` to create a file called
/// `nul`, exactly as on Linux, because a POSIX script never means the device — it writes
/// `/dev/null`, which D7 maps explicitly.
#[must_use]
pub fn is_reserved_name(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy();

    // The name before the first dot is what Win32 matches against.
    let stem = name.split('.').next().unwrap_or(&name);
    RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// If an argument uses a Unix path spelling cash accepts, return the Windows spelling
/// it would have.
///
/// D4 forbids cash rewriting arguments, so this never *changes* anything — it exists so
/// the shell can explain a failure. `/c/src/main.tf` resolves fine for operations cash
/// performs itself (D3), but is passed verbatim to a command, and any tool without its
/// own MSYS-style translation has no idea what it means. That includes MS Coreutils and
/// the bundled builtins, so the failure is common and the error message —
/// "The system cannot find the path specified" — explains nothing.
///
/// Matches any drive letter, not just `C`.
#[must_use]
pub fn unix_drive_spelling(arg: &str) -> Option<PathBuf> {
    // `/tmp/...` is accepted by cash the same way `/c/...` is (D3/D7), and fails the
    // same way when handed to a command — including a bundled builtin, which opens paths
    // directly rather than through cash's file layer. Same cliff, same explanation.
    if arg == "/tmp" || arg.starts_with("/tmp/") {
        return Some(accept_path(arg));
    }

    let rest = arg.strip_prefix('/')?;
    let mut chars = rest.chars();

    let letter = chars.next()?;
    if !letter.is_ascii_alphabetic() {
        return None;
    }

    // The letter must be the whole first segment, and be *followed* by a path.
    //
    // A bare `/d` is excluded deliberately: it is far more often a command flag —
    // `cmd.exe /d /s /c` — than a reference to drive D, and warning about it produced a
    // false positive on one of the most common invocations there is. The diagnostic is
    // only worth having if it is quiet when it is wrong.
    if chars.next() != Some('/') {
        return None;
    }

    Some(accept_path(arg))
}

/// The file a tool of cash's own opens for the name `name`, `/d/x` as `D:/x`.
///
/// `/c/x` (any drive) and `/tmp/x` as cash reads them (D3), as an MSYS tool opens them
/// (D82); any other name as written, so that what the tool says of it is what it was given.
/// `sed`, `awk`, `diff` and `cmp` open their files so.
#[must_use]
pub fn tool_path(name: &str) -> PathBuf {
    unix_drive_spelling(name).unwrap_or_else(|| PathBuf::from(name))
}

/// What a Windows program is given for the argument `arg` under `unixpaths` (D82), as
/// MSYS gives it, or `None` when it goes as written.
///
/// A whole word that [`unix_drive_spelling`] reads as a path, `/c/x` or `/tmp/x`, becomes
/// `C:/x`; so does the value after the first `=` of `--opt=/c/x` or `NAME=/c/x`. A word
/// beginning `//` and a letter segment, `//c/x`, is MSYS's escape for a literal `/c/x`.
/// Nothing else is rewritten: no lists, and no word that names no drive (`/q`, `/c` alone,
/// a regular expression `/a/`), so `cmd /c` reaches cmd as typed.
#[must_use]
pub fn windows_argument(arg: &str) -> Option<String> {
    if let Some(rest) = arg.strip_prefix("//") {
        let mut chars = rest.chars();
        let letter = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
        if letter && matches!(chars.next(), None | Some('/')) {
            return Some(format!("/{rest}"));
        }
    }
    // A drive's root alone, `/a/`, is more often a pattern than a path.
    let path_in = |word: &str| {
        unix_drive_spelling(word).filter(|_| word.len() > 3 || word.starts_with("/tmp"))
    };
    if let Some(path) = path_in(arg) {
        return Some(render(&path));
    }
    let (head, value) = arg.split_once('=')?;
    let named = head.starts_with('-')
        || head
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && head.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let path = path_in(value).filter(|_| named)?;
    Some(format!("{head}={}", render(&path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory that exists is its own; one that was deleted gives the nearest
    /// existing one above it, and a path with no existing ancestor stays as it was.
    #[test]
    fn a_program_s_directory_falls_back_to_the_nearest_existing_one() {
        let dir = std::env::temp_dir();
        assert_eq!(nearest_existing(&dir), dir);
        let gone = dir.join("cash-nearest-existing-gone").join("deeper");
        assert_eq!(nearest_existing(&gone), dir);
        let nowhere = Path::new(r"\\?\Q:\no\such\place");
        assert_eq!(nearest_existing(nowhere), nowhere);
    }

    /// A directory too long for a program to start in, with no short name to fall back
    /// on (it does not exist, so Windows has none for it), is refused with the reason.
    #[test]
    fn a_directory_too_long_without_a_short_name_says_why() {
        let long = PathBuf::from(format!(r"C:\{}", "x".repeat(300)));
        let error = process_directory(&long).unwrap_err().to_string();
        assert!(
            error.contains("too long for Windows to start a program in"),
            "{error}"
        );
        assert!(error.contains("no short name"), "{error}");
    }

    #[test]
    fn a_climb_past_a_drive_s_top_or_slash_reaches_slash() {
        let joined = |directory, name| unix_join(directory, name);
        assert_eq!(joined("/c", "..").as_deref(), Some("/"));
        assert_eq!(joined("/d/x", "../..").as_deref(), Some("/"));
        assert_eq!(joined("/", "..").as_deref(), Some("/"));
        assert_eq!(joined("/e/src", "/").as_deref(), Some("/"));
        assert_eq!(joined("/e/src", "//").as_deref(), Some("/"));
        assert_eq!(joined("/e", "./x//y/").as_deref(), Some("/e/x/y"));
        assert_eq!(joined("/c", "/d/x").as_deref(), Some("/d/x"));
        assert_eq!(
            joined("//server/share/x", "../..").as_deref(),
            Some("//server/share")
        );
        assert_eq!(joined("C:/x", ".."), None);
    }

    #[test]
    fn a_directory_s_drive_root_is_its_own() {
        assert_eq!(drive_root(Path::new("D:/src/x")), PathBuf::from("D:/"));
        assert_eq!(drive_root(Path::new("E:/")), PathBuf::from("E:/"));
        assert_eq!(
            drive_root(Path::new("//server/share/x")),
            PathBuf::from("//server/share/")
        );
    }
}
