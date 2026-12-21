//! Capturing and re-rendering this process's standard output — **D3** in service of
//! **D48**.
//!
//! D48 bundles uutils and findutils inside the cash binary so that a single executable
//! carries its own userland. Those utilities are excellent and cash does not want to
//! reimplement them — but they are portable Rust, so the handful that *synthesise* an
//! absolute path render it the way Windows spells it: `mktemp -d` prints
//! `C:\Users\me\AppData\Local\Temp\tmp.AbCdEf`.
//!
//! That collides with D3, which says cash renders `C:/...` and never backslashes. It is
//! not merely cosmetic. `d=$(mktemp -d)` seeds that spelling into a variable that the
//! script then composes into other commands, and the first one to treat `\` as an escape
//! rather than a separator silently mangles it — `find "$d" | xargs grep` turns
//! `C:\Users\me\...` into `C:Usersme...`, which then simply does not exist.
//!
//! Tools that merely *echo back* a path they were given — `find`, `wc`, `grep -l`,
//! `dirname` — need nothing: they preserve whatever spelling reached them, so fixing the
//! sources fixes the whole pipeline.
//!
//! The mechanism is deliberately blunt: redirect `STD_OUTPUT_HANDLE` at a temp file for
//! the duration of the call, then render each line of what was written. A temp file
//! rather than a pipe because a pipe would deadlock if the utility ever outran its 64 KiB
//! buffer, and these outputs are a few hundred bytes.
//!
//! # Standard input, without reading ahead
//!
//! [`RawStdin`] is the other half: how the shell itself reads the standard input it was
//! started with. See it for why `std::io::stdin()` will not do.

use std::io::{Read, Seek, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{
    CompareObjectHandles, ERROR_INVALID_HANDLE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};

use crate::path;

/// This process's standard input, read without reading ahead: a read takes what the
/// caller's buffer holds and leaves the rest where it was.
///
/// `std::io::stdin()` reads through a buffer that every `Stdin` of the process shares,
/// and its first read of a pipe takes all the pipe holds. For a shell that is wrong
/// twice over:
///
/// - What a command does not read belongs to the next one, and a program the shell
///   starts inherits the handle, not the buffer. `printf 'a\nb\n' | cash -c 'read x; cat'`
///   printed nothing for `cat`: `b` was in the buffer of a shell that did not want it.
/// - Nothing can ask whether that buffer holds anything. `read -t` waits on the handle
///   before each byte, and after the first byte it waited on a pipe the library had
///   emptied: with the writer still there, `read -t 1` kept `a` of a line that had
///   arrived whole, and timed out.
///
/// Bash reads a pipe a byte at a time for the same reasons. So every reader of standard
/// input inside the shell comes through here (`read`, `mapfile` and the builtins, by way
/// of cash-core's `OpenFile::Stdin`, and the reader of a script given on standard input),
/// and none may use `std::io::stdin()` to read: what one of them took into the library's
/// buffer, the others and every child would never see.
///
/// A console is left to the standard library. It hands over a line at a time, so nothing
/// is read ahead there, and the library reads it as UTF-16 and converts it, which a read
/// of the handle does not.
#[derive(Clone, Copy, Debug, Default)]
pub struct RawStdin;

/// The standard input handle last found not to be a console's, so that [`RawStdin`] asks
/// once. Null until then, which no standard input read here is.
static NOT_A_CONSOLE: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

impl Read for RawStdin {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::mem::ManuallyDrop;
        use std::os::windows::io::FromRawHandle;

        let mut stdin = std::io::stdin();
        let handle = stdin.as_raw_handle();

        // No standard input at all, or one since closed, reads as its end: what the
        // standard library makes of it, here and after the read below.
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Ok(0);
        }

        // Asked once for a handle that is not a console's: a reader that takes a byte at
        // a time would otherwise ask before every byte, which on a file costs as much
        // as the read.
        if NOT_A_CONSOLE.load(Ordering::Relaxed) != handle {
            let mut mode = 0u32;
            // SAFETY: `GetConsoleMode` writes the mode to a valid local, and fails for a
            // handle that is not a console's rather than faulting.
            if unsafe { GetConsoleMode(handle, &raw mut mode) } != 0 {
                return stdin.read(buf);
            }
            NOT_A_CONSOLE.store(handle, Ordering::Relaxed);
        }

        // SAFETY: `handle` is this process's standard input, open for as long as the
        // process lives. `ManuallyDrop` keeps the `File` from closing it: the handle is
        // borrowed, and closing it would take standard input away from everyone else.
        // Read as a `File`, the end of a pipe whose writers have gone is end of input,
        // and a handle opened for overlapped I/O is waited for.
        let file = ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle) });
        match (&*file).read(buf) {
            Err(error) if error.raw_os_error() == i32::try_from(ERROR_INVALID_HANDLE).ok() => Ok(0),
            result => result,
        }
    }
}

/// Puts a standard handle back when dropped, including while unwinding: which one, and
/// the value it had.
struct RestoreStdHandle(STD_HANDLE, HANDLE);

impl Drop for RestoreStdHandle {
    fn drop(&mut self) {
        // Nothing useful can be done if this fails, and failing here while already
        // unwinding would lose the original error.
        // SAFETY: `self.1` is the handle `GetStdHandle` returned before the swap, so
        // putting it back is restoring the value the OS gave us.
        unsafe { SetStdHandle(self.0, self.1) };
    }
}

/// Write bytes to this process's *current* standard-output handle.
///
/// Rust's `println!` goes through `std::io::stdout()`, which the test harness — and
/// anything else calling `set_output_capture` — can divert to a thread-local buffer.
/// That is the right behaviour for a test's own output and the wrong one for a utility's
/// results, which have to land wherever the shell's redirections put them.
///
/// # Errors
///
/// Returns an error if the handle cannot be written to.
pub fn write_stdout(bytes: &[u8]) -> std::io::Result<()> {
    use std::mem::ManuallyDrop;
    use std::os::windows::io::FromRawHandle;

    // SAFETY: `GetStdHandle` takes a valid standard-handle id and only reads process
    // state; it returns a handle or a sentinel, never dereferencing anything.
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };

    // SAFETY: `handle` is this process's standard output, which is open for writing for
    // as long as the process lives. `ManuallyDrop` keeps the `File` from closing it: the
    // handle is borrowed, not owned, and closing it would take stdout away from everyone
    // else.
    let mut file = ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle.cast()) });
    file.write_all(bytes)?;
    file.flush()
}

/// Run `body` with this process's standard output redirected to a temporary file, and
/// return what it wrote alongside its value.
///
/// Standard error is untouched: diagnostics should reach the user immediately and in
/// order, and they are not paths.
///
/// **Not safe to call concurrently from two threads of one process** — the standard
/// handle is process-wide, so overlapping captures would collect each other's output.
/// The bundled dispatcher calls this once, before any shell state or task runtime
/// exists, which is why that is not a constraint in practice.
///
/// The file is one Windows deletes when its handle is closed, so none is left behind
/// however the capture ends: a `body` that panics, one that exits the process, a process
/// that is killed. A body that panicked used to leave its file, and a later process that
/// was given the same pid then found the name taken and could not capture: a bundled
/// tool ran without its paths rendered, and the test of this failed now and then
/// (2026-09-30). A name this process makes is this process's, so a file already there is
/// a leftover and is written over.
///
/// # Errors
///
/// Returns an error if the temporary file cannot be created or read, or if the standard
/// handle cannot be replaced. In that case `body` is not run.
pub fn with_captured_stdout<T>(body: impl FnOnce() -> T) -> Result<(T, Vec<u8>), CaptureError<T>> {
    use std::os::windows::fs::OpenOptionsExt as _;

    let path = capture_file_path();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path)
        .map_err(CaptureError::NotRun)?;

    // Whatever is already buffered belongs to the real standard output, not to the
    // capture.
    let _ = std::io::stdout().flush();

    // SAFETY: as above — reads the process's standard-handle table and returns a handle.
    let saved = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };

    // SAFETY: `file` is open and outlives the redirection, since it is dropped only
    // after `RestoreStdHandle` has put `saved` back. `SetStdHandle` stores the value and
    // does not take ownership of it.
    if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, file.as_raw_handle() as HANDLE) } == 0 {
        return Err(CaptureError::NotRun(std::io::Error::last_os_error()));
    }

    let value = {
        let _restore = RestoreStdHandle(STD_OUTPUT_HANDLE, saved);
        let value = body();
        // Flush inside the guard: buffered bytes must land in the capture file, not in
        // the caller's real standard output after it is restored.
        let _ = std::io::stdout().flush();
        value
    };

    let mut captured = Vec::new();
    if let Err(error) = file.rewind().and_then(|()| file.read_to_end(&mut captured)) {
        return Err(CaptureError::Lost(value, error));
    }
    Ok((value, captured))
}

/// Why [`with_captured_stdout`] gives no output.
///
/// Whether the body ran tells the caller whether it may run it another way. A tool that
/// had run was run again when its output could not be read back, so `mktemp` made a
/// second file (BIN-07).
#[derive(Debug)]
pub enum CaptureError<T> {
    /// The capture could not be set up, and the body did not run.
    NotRun(std::io::Error),
    /// The body ran, giving this value, but what it wrote could not be read back.
    Lost(T, std::io::Error),
}

/// Runs `body` so that when the reader of this process's standard output goes away, the
/// process ends at once with 141 and says nothing, as SIGPIPE ends a Unix program (D71).
///
/// Windows has no SIGPIPE: a program's next write fails, and the program says so and
/// ends as it likes. A bundled tool said `seq: write error: Broken pipe` and ended 0 or 1
/// after `seq 1 1000000 | head -1`, where Bash's `seq` ends with 141 in silence. When
/// standard output is a pipe, `body` writes into a pipe of its own instead, and a thread
/// passes what it writes on; when the passing on finds the reader gone, the process is
/// ended there, before the tool hears of it. Otherwise `body` just runs.
pub fn with_broken_pipe_ending<T>(body: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};

    // SAFETY: reads the process's standard-handle table and returns a handle.
    let real = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if real.is_null() || real == INVALID_HANDLE_VALUE {
        return body();
    }
    // SAFETY: `GetFileType` only asks about the handle, whatever it is.
    if unsafe { GetFileType(real) } != FILE_TYPE_PIPE {
        return body();
    }
    let Ok((reader, writer)) = std::io::pipe() else {
        return body();
    };

    // Whatever is already buffered belongs to the real standard output.
    let _ = std::io::stdout().flush();
    // SAFETY: `writer` stays open until `RestoreStdHandle` has put `real` back. `SetStdHandle`
    // stores the value and does not take ownership of it.
    if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, writer.as_raw_handle() as HANDLE) } == 0 {
        return body();
    }

    let real_value = real as usize;
    REAL_STDOUT.store(real_value, Ordering::Relaxed);
    let relay = std::thread::Builder::new()
        .name("cash-stdout-relay".into())
        .spawn(move || relay_or_end(reader, real_value as HANDLE));

    // A standard error that is the same pipe, as `2>&1` makes it, goes through the relay
    // too: written past it, an error came before the output written ahead of it, or
    // inside one of its lines, once the relay fell behind on a busy machine.
    // SAFETY: reads the process's standard-handle table and compares two handles.
    let error = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    // SAFETY: as above; `CompareObjectHandles` only asks whether two handles name one
    // object.
    let error_joins = !error.is_null()
        && error != INVALID_HANDLE_VALUE
        && unsafe { CompareObjectHandles(error, real) } != 0;
    // SAFETY: as for standard output, `writer` outlives the guard that puts `error` back.
    let error_joined = error_joins
        && unsafe { SetStdHandle(STD_ERROR_HANDLE, writer.as_raw_handle() as HANDLE) } != 0;

    let value = {
        let _restore = RestoreStdHandle(STD_OUTPUT_HANDLE, real);
        let _restore_error = error_joined.then(|| RestoreStdHandle(STD_ERROR_HANDLE, error));
        let value = body();
        // Flush inside the guard: buffered bytes go through the relay.
        let _ = std::io::stdout().flush();
        value
    };
    // The relay's input ends with its last write end, and it has passed everything on
    // when it returns.
    drop(writer);
    if let Ok(relay) = relay {
        let _ = relay.join();
    }
    REAL_STDOUT.store(0, Ordering::Relaxed);
    value
}

/// The process's real standard output while [`with_broken_pipe_ending`] relays to it, 0
/// otherwise: the handle whose reader [`stdout_reader_gone`] asks about.
static REAL_STDOUT: AtomicUsize = AtomicUsize::new(0);

/// Whether the reader of this process's standard output, a pipe, has gone.
///
/// The relay's real one if there is a relay. For a program that waits rather than
/// writes, as `tail -f` does, to end as it would on its next write, as GNU's tail asks
/// (`check_output_alive`). False when it cannot be asked, or is no pipe.
#[must_use]
pub fn stdout_reader_gone() -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};

    let handle = match REAL_STDOUT.load(Ordering::Relaxed) {
        // SAFETY: reads the process's standard-handle table and returns a handle.
        0 => unsafe { GetStdHandle(STD_OUTPUT_HANDLE) },
        real => real as HANDLE,
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    // SAFETY: `GetFileType` only asks about the handle, whatever it is.
    let pipe = unsafe { GetFileType(handle) } == FILE_TYPE_PIPE;
    pipe && pipe_reader_gone(handle) == Some(true)
}

/// Ends the process as SIGPIPE ends a Unix program whose reader has gone: at once, with
/// 141, nothing run or written on the way out (D71).
pub fn end_for_a_gone_reader() -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    // SAFETY: returns the pseudo-handle of this process.
    let this = unsafe { GetCurrentProcess() };
    // SAFETY: `this` is the pseudo-handle of this process.
    unsafe { TerminateProcess(this, 141) };
    // TerminateProcess on this process does not return; should it, exit as plainly.
    std::process::exit(141)
}

/// Passes what `reader` gives on to `real`, the process's standard output, until it
/// ends; ends the process with 141 when the reader of `real` has gone.
fn relay_or_end(mut reader: std::io::PipeReader, real: HANDLE) {
    use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA, GetLastError};
    use windows_sys::Win32::Storage::FileSystem::WriteFile;

    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let mut sent = 0;
        while sent < n {
            let rest = buf.get(sent..n).unwrap_or_default();
            let mut written = 0u32;
            // SAFETY: `real` is the process's standard output, open for its life; the
            // buffer and its length go together.
            let ok = unsafe {
                WriteFile(
                    real,
                    rest.as_ptr(),
                    u32::try_from(rest.len()).unwrap_or(u32::MAX),
                    &raw mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                // SAFETY: called right after the failed call.
                let error = unsafe { GetLastError() };
                if error == ERROR_NO_DATA || error == ERROR_BROKEN_PIPE {
                    end_for_a_gone_reader();
                }
                return;
            }
            sent += written as usize;
        }
    }
}

/// A unique name for one capture. The process id plus a counter is enough: captures are
/// per-process and never concurrent, since the bundled dispatch owns the whole process.
fn capture_file_path() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let n = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    crate::path::temp_dir().join(format!("cash-capture-{}-{n}.tmp", std::process::id()))
}

/// Re-render every path in a utility's output in cash's canonical spelling (D3).
///
/// Output is treated as a list of fields separated by `\n` or `\0` — the latter because
/// `realpath -z` and `readlink -z` exist and are the safe way to pass paths onward. Each
/// separator is preserved exactly, so a trailing newline stays a trailing newline and a
/// NUL-delimited stream stays NUL-delimited.
///
/// A field that is not valid UTF-8 is passed through untouched rather than guessed at.
/// Under a shell's `unixpaths` (D82), which a bundled tool inherits, a path is `/c/...`.
#[must_use]
pub fn render_paths(output: &[u8]) -> Vec<u8> {
    let unix_paths = path::unix_paths_inherited();
    let mut out = Vec::with_capacity(output.len());
    let mut field_start = 0usize;

    for (index, &byte) in output.iter().enumerate() {
        if byte == b'\n' || byte == b'\0' {
            push_rendered(&mut out, &output[field_start..index], unix_paths);
            out.push(byte);
            field_start = index + 1;
        }
    }
    push_rendered(&mut out, &output[field_start..], unix_paths);

    out
}

fn push_rendered(out: &mut Vec<u8>, field: &[u8], unix_paths: bool) {
    match std::str::from_utf8(field) {
        Ok(text) if !text.is_empty() => {
            out.extend_from_slice(path::shown(unix_paths, Path::new(text)).as_bytes());
        }
        _ => out.extend_from_slice(field),
    }
}

/// Whether the reader of the pipe whose writing end is `handle` has gone, from the pipe's
/// state (`FILE_PIPE_CLOSING_STATE`); `None` when it cannot be asked: not a pipe, or a
/// handle without `FILE_READ_ATTRIBUTES`.
fn pipe_reader_gone(handle: HANDLE) -> Option<bool> {
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    /// `FILE_PIPE_LOCAL_INFORMATION`, which windows-sys gates behind its kernel feature.
    #[repr(C)]
    #[derive(Default)]
    struct PipeLocalInformation {
        named_pipe_type: u32,
        named_pipe_configuration: u32,
        maximum_instances: u32,
        current_instances: u32,
        inbound_quota: u32,
        read_data_available: u32,
        outbound_quota: u32,
        write_quota_available: u32,
        named_pipe_state: u32,
        named_pipe_end: u32,
    }
    type QueryInformationFile = unsafe extern "system" fn(
        HANDLE,
        *mut IO_STATUS_BLOCK,
        *mut core::ffi::c_void,
        u32,
        i32,
    ) -> i32;
    const FILE_PIPE_LOCAL_INFORMATION: i32 = 24;
    const FILE_PIPE_CLOSING_STATE: u32 = 4;

    let query = crate::handles::ntdll(c"NtQueryInformationFile")?;
    // SAFETY: the documented signature of NtQueryInformationFile.
    let query = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryInformationFile>(query)
    };
    let mut status = IO_STATUS_BLOCK::default();
    let mut information = PipeLocalInformation::default();
    // SAFETY: a handle, an IO_STATUS_BLOCK and a buffer of the size given.
    let code = unsafe {
        query(
            handle,
            &raw mut status,
            (&raw mut information).cast(),
            u32::try_from(size_of::<PipeLocalInformation>()).unwrap_or(0),
            FILE_PIPE_LOCAL_INFORMATION,
        )
    };
    (code >= 0).then_some(information.named_pipe_state == FILE_PIPE_CLOSING_STATE)
}

#[cfg(test)]
mod pipe_state_tests {
    use super::*;

    #[test]
    fn a_pipe_says_when_its_reader_has_gone() {
        let (reader, writer) = std::io::pipe().unwrap();
        let handle = writer.as_raw_handle() as HANDLE;
        let open = pipe_reader_gone(handle);
        drop(reader);
        let gone = pipe_reader_gone(handle);
        assert_eq!((open, gone), (Some(false), Some(true)));
    }
}
