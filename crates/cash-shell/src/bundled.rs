//! Bundled commands: utilities that ship inside the cash binary.
//!
//! Utilities are shipped busybox-style (one binary, many names) but execute
//! as a subprocess of cash so that shell redirections, pipes, and
//! process-group state are honored by code that reads/writes the host
//! process's standard fds (e.g., uutils crates).
//!
//! ## Protocol
//!
//! The cash binary recognizes a hidden first-position argument
//! [`DISPATCH_FLAG`] followed by `<NAME> [ARGS...]`. When present, cash
//! dispatches early in `main()` to the registered function for `NAME`, before
//! any shell state is built, and exits with the function's return code. The
//! dispatched function has the same signature as `uutils`' `uumain`:
//! `fn(Vec<OsString>) -> i32`, with the bundled name as `argv[0]`.
//!
//! ## Shell integration
//!
//! For every entry in the registry, [`register_shims`] installs a
//! builtin (using `register_builtin_if_unset`, so the shell's own builtins always
//! win on conflict). The builtin's execution path uses cash-core's existing
//! external-command machinery to spawn `current_exe() <DISPATCH_FLAG> <name>
//! <args...>`, inheriting the shell's redirection state for free.
//!
//! The mechanism is generic — the registry is just `name → fn pointer`. The
//! `bundled-coreutils` feature populates it with uutils, but
//! anything matching the signature can be registered.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use cash_core::ExecutionExitCode;
use cash_core::builtins::{BoxFuture, ContentOptions, ContentType, Registration};
use cash_core::commands::{self, CommandArg, ExecutionContext};
use cash_core::extensions::ShellExtensions;
use cash_win32::stdio::CaptureError;

/// The leading flag that signals a bundled-command dispatch.
///
/// Deliberately obscure so that it's unlikely to collide with future
/// first-class shell flags or with scripts that happen to contain the
/// literal token.
pub const DISPATCH_FLAG: &str = "--invoke-bundled";

/// Signature of a bundled command's entry point — matches `uu_*::uumain`.
pub type BundledFn = fn(args: Vec<OsString>) -> i32;

/// Process-wide registry. Set once at startup, read on each shim invocation
/// (and during bundled-dispatch fast path).
static REGISTRY: OnceLock<HashMap<String, BundledFn>> = OnceLock::new();

/// Cached path to the running cash executable. Populated lazily on first
/// shim invocation; left as `Err`-equivalent if `current_exe()` fails.
static SELF_EXE: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Installs the bundled-command registry. Idempotent: only the first call
/// takes effect.
#[expect(
    clippy::implicit_hasher,
    reason = "registry uses the default hasher; callers build with HashMap::new()"
)]
pub fn install(commands: HashMap<String, BundledFn>) {
    let _ = REGISTRY.set(commands);
}

fn run_awk_bundled(args: Vec<OsString>) -> i32 {
    cash_awk::run_awk(args)
}

fn run_bc_bundled(args: Vec<OsString>) -> i32 {
    cash_bc::run_bc(args)
}

fn run_ping_bundled(args: Vec<OsString>) -> i32 {
    cash_builtins::ping::run_ping(args)
}

fn run_sed_bundled(args: Vec<OsString>) -> i32 {
    cash_sed::uumain(args.into_iter())
}

fn run_diff_bundled(args: Vec<OsString>) -> i32 {
    cash_diffutils::run_diff(args)
}

fn run_cmp_bundled(args: Vec<OsString>) -> i32 {
    cash_diffutils::run_cmp(args)
}

/// Installs the registry from all compiled-in providers.
///
/// Providers are controlled by Cargo features. Binaries should call this
/// once, before [`maybe_dispatch`], so both the dispatch fast path and the
/// shell's shim builtins see a populated registry.
pub fn install_default_providers() {
    #[allow(unused_mut)]
    let mut commands: HashMap<String, BundledFn> = HashMap::new();

    #[cfg(feature = "bundled-coreutils")]
    commands.extend(cash_coreutils_builtins::bundled_commands());

    commands.insert("awk".to_string(), run_awk_bundled);
    commands.insert("sed".to_string(), run_sed_bundled);
    // `diff` and `cmp` from uutils diffutils, with GNU diffutils' interface (D76).
    commands.insert("diff".to_string(), run_diff_bundled);
    commands.insert("cmp".to_string(), run_cmp_bundled);
    commands.insert("bc".to_string(), run_bc_bundled);
    commands.insert("ping".to_string(), run_ping_bundled);

    install(commands);
}

/// Returns the registered bundled commands, if [`install`] was called.
#[must_use]
pub fn registry() -> Option<&'static HashMap<String, BundledFn>> {
    REGISTRY.get()
}

/// Runs the bundled-command fast path if the process was invoked for it.
///
/// If the process was invoked as `cash <DISPATCH_FLAG> <NAME> [ARGS...]`
/// (with `<DISPATCH_FLAG>` as the very first argument after `argv[0]`), runs
/// the registered function and returns its exit code as `Some(code)`. The
/// caller is responsible for exiting the process with that code —
/// centralizing the exit call in the binary's `main()` keeps destructors /
/// panic hooks / tracing guards in the loop.
///
/// Returns `None` when the process was not invoked as a bundled dispatch, so
/// normal shell startup can proceed.
///
/// The dispatch flag is only recognized in the leading position so that
/// ordinary scripts and command lines containing the literal token elsewhere
/// are not affected.
#[must_use]
pub fn maybe_dispatch() -> Option<i32> {
    let mut raw = std::env::args_os();
    let _argv0 = raw.next();
    let first = raw.next()?;
    if first != DISPATCH_FLAG {
        return None;
    }

    // Everything after `DISPATCH_FLAG` belongs to the bundled command. The
    // first such argument is the command name; subsequent arguments form its
    // argv (with the name itself supplied as argv[0] to match the convention
    // `uutils` and most CLI tools expect).
    let rest: Vec<OsString> = raw.collect();
    let Some((name, args)) = rest.split_first() else {
        eprintln!("cash: {DISPATCH_FLAG} requires a command name");
        return Some(exit_code(ExecutionExitCode::InvalidUsage));
    };

    // The registry is keyed by UTF-8 `String`, so a non-UTF-8 name can never
    // match. Reject up front rather than allocating a lossy-substituted
    // lookup key that could accidentally collide with a real registration.
    let Some(name_str) = name.to_str() else {
        eprintln!("cash: unknown bundled command: {}", name.to_string_lossy());
        return Some(exit_code(ExecutionExitCode::NotFound));
    };

    if name_str == MSYS_RELAY {
        let [tool, program, rest @ ..] = args else {
            eprintln!("cash: {DISPATCH_FLAG} {MSYS_RELAY} requires a tool and a program");
            return Some(exit_code(ExecutionExitCode::InvalidUsage));
        };
        return Some(cash_win32::msys::relay(
            &tool.to_string_lossy(),
            program,
            rest,
        ));
    }

    if name_str == SUDO_ELEVATE || name_str == SUDO_AS {
        return Some(sudo_caller(name_str, args));
    }

    // The elevated side: the caller's terminal taken, then the command it carries, a
    // bundled command line of its own (`--sudo-owner SID PROGRAM ...`).
    let (name, name_str, args) = if name_str == SUDO_ATTACH {
        let [pid, attach, stdin, stdout, stderr, dir, command @ ..] = args else {
            eprintln!("cash: {DISPATCH_FLAG} {SUDO_ATTACH} requires the caller and a command");
            return Some(exit_code(ExecutionExitCode::InvalidUsage));
        };
        let caller = cash_win32::elevate::Caller {
            pid,
            attach,
            handles: [stdin, stdout, stderr],
            dir,
        };
        if let Err(status) = cash_win32::elevate::take_callers_terminal(&caller) {
            return Some(status);
        }
        let Some((name, args)) = command.split_first() else {
            return Some(exit_code(ExecutionExitCode::InvalidUsage));
        };
        (name, name.to_str().unwrap_or_default(), args)
    } else {
        (name, name_str, args)
    };

    if name_str == SUDO_OWNER {
        let [sid, program, rest @ ..] = args else {
            eprintln!("cash: {DISPATCH_FLAG} {SUDO_OWNER} requires a SID and a program");
            return Some(exit_code(ExecutionExitCode::InvalidUsage));
        };
        return Some(cash_win32::account::run_owned_by(
            &sid.to_string_lossy(),
            program,
            rest,
        ));
    }

    let Some(func) = REGISTRY.get().and_then(|r| r.get(name_str)) else {
        eprintln!("cash: unknown bundled command: {name_str}");
        return Some(exit_code(ExecutionExitCode::NotFound));
    };

    // The tool opens `/dev/stdin`, `/dev/null` and the rest as a redirection does (D7):
    // in this process only, which runs nothing but the tool.
    cash_win32::devices::install();

    let mut argv: Vec<OsString> = Vec::with_capacity(1 + args.len());
    argv.push(name.clone());
    if takes_file_operands(name_str) {
        argv.extend(args.iter().map(|arg| file_operand(name_str, arg)));
    } else {
        argv.extend(args.iter().cloned());
    }

    // And it is `cut` to itself, not `cash.exe`, in its messages.
    cash_win32::cmdline::present(&argv);

    if path_emitting(name_str) && !asks_for_help(args) {
        return Some(run_rendering_paths(*func, argv));
    }

    if name_str == "uname" && !asks_for_help(args) {
        return Some(run_unified_uname(*func, argv));
    }

    #[cfg(feature = "bundled-coreutils")]
    let argv = relaying_msys_command(cash_for_scripts(cash_for_builtins(cash_for_shell_names(
        argv,
    ))));

    // A tool that runs a command hands it its standard output, which would keep the
    // relay's pipe open after the tool is done.
    if matches!(name_str, "env" | "timeout") {
        return Some(func(argv));
    }
    // Its reader going away ends it with 141, as SIGPIPE does (D71).
    Some(cash_win32::stdio::with_broken_pipe_ending(|| func(argv)))
}

/// The bundled-dispatch name of [`cash_win32::msys::relay`]: `cash --invoke-bundled
/// --msys-relay TOOL PROGRAM [ARGS...]`. Not a utility, so never a builtin; the leading
/// dashes keep it from colliding with one.
const MSYS_RELAY: &str = "--msys-relay";

/// The bundled-dispatch name of [`cash_win32::account::run_owned_by`], the elevated side
/// of `sudo`: `cash --invoke-bundled --sudo-owner SID PROGRAM [ARGS...]`. Not a utility
/// either; `cash_builtins` builds the command line.
const SUDO_OWNER: &str = "--sudo-owner";

/// The caller's side of `sudo` elevating in this terminal by itself,
/// [`cash_win32::elevate::run_elevated_here`]: `cash --invoke-bundled --sudo-elevate
/// COMMAND...`, where COMMAND is a bundled command line, `--sudo-owner SID PROGRAM ...`.
const SUDO_ELEVATE: &str = "--sudo-elevate";

/// The caller's side of `sudo -u USER` and `su USER`,
/// [`cash_win32::elevate::run_as_user_here`]: `cash --invoke-bundled --sudo-as WHO USER
/// COMMAND...`, COMMAND as for [`SUDO_ELEVATE`].
const SUDO_AS: &str = "--sudo-as";

/// The caller's side of `sudo`, [`SUDO_ELEVATE`] or [`SUDO_AS`]: its status.
fn sudo_caller(name: &str, args: &[OsString]) -> i32 {
    let Some(own) = self_exe() else {
        eprintln!("sudo: cash cannot find its own executable");
        return 1;
    };
    if name == SUDO_ELEVATE {
        return cash_win32::elevate::run_elevated_here(own, args);
    }
    let [who, user, command @ ..] = args else {
        eprintln!("cash: {DISPATCH_FLAG} {SUDO_AS} requires a name, a user and a command");
        return exit_code(ExecutionExitCode::InvalidUsage);
    };
    cash_win32::elevate::run_as_user_here(
        own,
        &who.to_string_lossy(),
        &user.to_string_lossy(),
        command,
    )
}

/// The elevated side, [`cash_win32::elevate::take_callers_terminal`]: `cash
/// --invoke-bundled --sudo-attach PID ATTACH IN OUT ERR DIR COMMAND...`.
const SUDO_ATTACH: &str = "--sudo-attach";

/// `argv` for a bundled `env` or `timeout` whose command is a bare `sh`, `bash` or
/// `cash`, with cash itself in its place, as every other way of running those names
/// reaches it (D7). The tools search `PATH`, which finds Git's bash, or the WSL launcher
/// in `System32`. A path still reaches the program it names.
#[cfg(feature = "bundled-coreutils")]
fn cash_for_shell_names(argv: Vec<OsString>) -> Vec<OsString> {
    let Some(operand) = cash_coreutils_builtins::command_operand(&argv) else {
        return argv;
    };
    let Some(program) = operand.args.get(operand.index) else {
        return argv;
    };
    let name = program.to_string_lossy();
    let stem = std::path::Path::new(name.as_ref())
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase());
    let is_shell = !name.contains(['/', '\\'])
        && stem.is_some_and(|stem| matches!(stem.as_str(), "sh" | "bash" | "cash"));
    let (true, Some(exe)) = (is_shell, self_exe()) else {
        return argv;
    };
    // The cash it starts learns the name, `bash` or `sh` (POSIX mode), as one the shell
    // starts does (EXE-12). The tool starts it with this process's environment.
    // SAFETY: this runs before the tool does, while this process, which runs nothing but
    // the tool, has its one thread; nothing reads the environment while it changes.
    unsafe { std::env::set_var(cash_core::commands::ARGV0_VARIABLE, name.as_ref()) };
    let mut args = operand.args;
    if let Some(slot) = args.get_mut(operand.index) {
        exe.as_os_str().clone_into(slot);
    }
    args
}

/// `argv` for a bundled `env` or `timeout` whose command is a cash builtin by its bare
/// name: cash runs it, as the shell runs the name (D48), where the tool's own search of
/// PATH found Git's program or nothing: `env time -p cmd` and `env echo x` were not found.
/// A bundled tool is started at once (`cash --invoke-bundled NAME`); another builtin in a
/// cash started for it, `cash -c '"$0" "$@"' NAME ARGS...`, where a name from a variable
/// is no keyword, so `time` is the command.
#[cfg(feature = "bundled-coreutils")]
fn cash_for_builtins(argv: Vec<OsString>) -> Vec<OsString> {
    let Some(operand) = cash_coreutils_builtins::command_operand(&argv) else {
        return argv;
    };
    let Some(program) = operand.args.get(operand.index) else {
        return argv;
    };
    let name = program.to_string_lossy().into_owned();
    if name.is_empty() || name.contains(['/', '\\']) {
        return argv;
    }
    let bundled = registry().is_some_and(|tools| tools.contains_key(&name));
    let builtin = bundled
        || cash_builtins::is_default_builtin::<crate::entry::BrushShellExtensions>(
            &name,
            cash_builtins::BuiltinSet::BashMode,
        );
    let (true, Some(exe)) = (builtin, self_exe()) else {
        return argv;
    };
    let mut args = operand.args;
    let tail = args.split_off(operand.index);
    if bundled {
        args.extend([exe.as_os_str().to_owned(), OsString::from(DISPATCH_FLAG)]);
    } else {
        args.extend([
            exe.as_os_str().to_owned(),
            OsString::from("-c"),
            OsString::from(r#""$0" "$@""#),
        ]);
    }
    args.extend(tail);
    args
}

/// `argv` for a bundled `env` or `timeout` whose command is not a Windows program but a
/// script: a `#!` script, a batch file or a PowerShell script; or a Unix system tool's
/// path, `/bin/rm`, which is no file.
///
/// The tools start their command with `CreateProcess`, which starts programs only, so
/// `timeout 10 ./test.sh` and `env X=1 ./run.sh` failed with `%1 is not a valid Win32
/// application`, status 126, where `nohup`, `xargs` and `find -exec` ran the script.
/// cash is handed the command instead, and runs it as the shell would run it, by its
/// `#!` line or its kind: `cash -c 'exec "$0" "$@"' SCRIPT ARGS...`.
#[cfg(feature = "bundled-coreutils")]
fn cash_for_scripts(argv: Vec<OsString>) -> Vec<OsString> {
    let Some(operand) = cash_coreutils_builtins::command_operand(&argv) else {
        return argv;
    };
    let Some(program) = operand.args.get(operand.index) else {
        return argv;
    };
    let mut cwd = std::env::current_dir().unwrap_or_default();
    if let Some(dir) = &operand.chdir {
        cwd = cwd.join(dir);
    }
    let path: Vec<PathBuf> = operand
        .path
        .clone()
        .or_else(|| std::env::var_os("PATH"))
        .map_or_default(|value| cash_win32::env::path_directories(&value));
    let pathext = cash_win32::resolve::process_pathext();
    let program = program.to_string_lossy();
    let Some(exe) = self_exe() else {
        return argv;
    };
    match cash_win32::resolve::resolve(&program, &path, &pathext, &cwd) {
        // `env cmd //c …` and `timeout 5 cmd //c …`, as written for Git Bash: cmd as the
        // shell starts it itself. Its switches with one slash; and named by its path in
        // Windows' spelling, as cmd reads a `/` in its own path as a switch, so
        // `timeout 5 C:/Windows/System32/cmd.exe /c …` found no path.
        Some(cash_win32::resolve::Dispatch::Native(target)) if cash_win32::cmd::is_cmd(&target) => {
            let mut args = operand.args;
            if let Some(slot) = args.get_mut(operand.index)
                && slot.to_string_lossy().contains(['/', '\\'])
            {
                *slot = cash_win32::path::to_backslash(&target).into();
            }
            if let Some(rest) = args.get_mut(operand.index + 1..) {
                cash_win32::cmd::switches_as_written_for_git_bash(rest);
            }
            return args;
        }
        // A program named `/c/x`, which `CreateProcess` cannot read, by the path it names.
        Some(cash_win32::resolve::Dispatch::Native(target))
            if cash_win32::path::unix_drive_spelling(&program).is_some() =>
        {
            let mut args = operand.args;
            if let Some(slot) = args.get_mut(operand.index) {
                *slot = target.into_os_string();
            }
            return args;
        }
        Some(cash_win32::resolve::Dispatch::Native(_)) => return argv,
        Some(_) => {}
        // `/bin/rm`, no file but a command cash runs as the shell would.
        None if cash_win32::path::system_tool(&program, &pathext).is_some() => {}
        None => return argv,
    }
    let mut args = operand.args;
    let tail = args.split_off(operand.index);
    args.extend([
        exe.as_os_str().to_owned(),
        OsString::from("-c"),
        OsString::from(r#"exec "$0" "$@""#),
    ]);
    args.extend(tail);
    args
}

/// `argv` for a bundled `env` or `timeout`, with an MSYS2 command routed through
/// [`MSYS_RELAY`] (D52).
///
/// Those tools spawn their command with `std::process::Command`, which encodes the
/// arguments the Microsoft way, and an MSYS2 program decodes them the Cygwin way. So the
/// tool is handed cash as its command instead, which decodes the Microsoft way, and cash
/// passes the arguments on in the program's own encoding. The program is looked up here
/// only to decide whether that detour is needed, along the PATH and in the directory the
/// tool will use as far as its options say; the relay looks it up again for real.
#[cfg(feature = "bundled-coreutils")]
fn relaying_msys_command(argv: Vec<OsString>) -> Vec<OsString> {
    let Some(operand) = cash_coreutils_builtins::command_operand(&argv) else {
        return argv;
    };
    let Some(program) = operand.args.get(operand.index) else {
        return argv;
    };
    let mut cwd = std::env::current_dir().unwrap_or_default();
    if let Some(dir) = &operand.chdir {
        cwd = cwd.join(dir);
    }
    let path: Vec<PathBuf> = operand
        .path
        .or_else(|| std::env::var_os("PATH"))
        .map_or_default(|value| cash_win32::env::path_directories(&value));
    // A bundled tool runs as a process of its own, whose environment the shell built.
    let pathext = cash_win32::resolve::process_pathext();
    let is_msys = cash_win32::msys::locate(program, &path, &pathext, &cwd)
        .is_some_and(|target| cash_win32::msys::is_msys_program(&target));
    let (true, Some(exe), Some(tool)) = (is_msys, self_exe(), argv.first()) else {
        return argv;
    };

    let mut args = operand.args;
    let tail = args.split_off(operand.index);
    args.extend([
        exe.as_os_str().to_owned(),
        OsString::from(DISPATCH_FLAG),
        OsString::from(MSYS_RELAY),
        tool.clone(),
    ]);
    args.extend(tail);
    args
}

/// Bundled utilities whose standard output is a list of paths they *construct*, rather
/// than paths they were handed (D3, §4 #14).
///
/// Keep this list minimal and justified. A utility belongs here only if every line it
/// writes to standard output is a filesystem path that it built itself:
///
/// - `mktemp` joins a template onto `TMPDIR`, and its output is nearly always captured
///   straight into a variable — the single largest source of backslash paths in scripts.
/// - `realpath` and `readlink -f` canonicalise, which on Windows means asking the OS,
///   which answers in backslashes.
///
/// Not here, deliberately: `find`, `grep -l`, `wc`, `du`, `dirname` and `basename` all
/// echo back a spelling that reached them from the script, so they are already correct
/// once their inputs are. `pwd` is a shell builtin and never reaches this dispatcher.
fn path_emitting(name: &str) -> bool {
    matches!(name, "mktemp" | "realpath" | "readlink")
}

/// Bundled tools whose operands are files: a `/c/x` among them, a whole word or the value of
/// `--opt=/c/x`, reaches the tool as `C:/x`, as an MSYS tool opens it (D3), by the rule a
/// Windows program's arguments follow under `unixpaths` (D82,
/// `cash_win32::path::windows_argument`). The tools open what they are handed, and Windows
/// has no `/c`.
///
/// Not here, deliberately: a tool that only handles text (`echo`, `printf`, `expr`,
/// `basename`, `dirname`, `seq`, `tr`, `test`), which must give `/c/x` back as written, and
/// `sed`, `awk`, `diff` and `cmp`, which read `/c/` themselves where they open a file, as
/// their scripts and patterns must not be rewritten.
fn takes_file_operands(name: &str) -> bool {
    matches!(
        name,
        "b2sum"
            | "base32"
            | "base64"
            | "basenc"
            | "bc"
            | "cat"
            | "cksum"
            | "comm"
            | "cp"
            | "csplit"
            | "cut"
            | "date"
            | "dd"
            | "df"
            | "dir"
            | "dircolors"
            | "du"
            | "expand"
            | "fmt"
            | "fold"
            | "head"
            | "join"
            | "link"
            | "ln"
            | "ls"
            | "md5sum"
            | "mkdir"
            | "mktemp"
            | "more"
            | "mv"
            | "nl"
            | "od"
            | "paste"
            | "pr"
            | "ptx"
            | "readlink"
            | "realpath"
            | "rm"
            | "rmdir"
            | "sha1sum"
            | "sha224sum"
            | "sha256sum"
            | "sha384sum"
            | "sha512sum"
            | "shred"
            | "shuf"
            | "sort"
            | "split"
            | "sum"
            | "sync"
            | "tac"
            | "tail"
            | "tee"
            | "touch"
            | "truncate"
            | "tsort"
            | "unexpand"
            | "uniq"
            | "unlink"
            | "vdir"
            | "wc"
    )
}

/// File tools that a drive itself is an operand of: a bare `/c` or `/c/` is `C:/` to them,
/// where Windows would read a `c` at the root of the current drive, which `mkdir` made and
/// `cp` wrote a file to.
///
/// Not here, deliberately: `rm`, `rmdir` and `unlink`, which have no business with a whole
/// drive; `ls` and `dir`, which read `/c` themselves; and the tools that read text, whose
/// `/c` is a delimiter (`paste -d /c`), a pattern (`csplit`) or a word (`shuf -e`).
fn takes_drives(name: &str) -> bool {
    matches!(
        name,
        "cp" | "df"
            | "du"
            | "ln"
            | "mkdir"
            | "mktemp"
            | "mv"
            | "readlink"
            | "realpath"
            | "sync"
            | "touch"
    )
}

/// `arg` as the file tool `name` is handed it: [`takes_file_operands`], [`takes_drives`].
fn file_operand(name: &str, arg: &OsString) -> OsString {
    let Some(text) = arg.to_str() else {
        return arg.clone();
    };
    if takes_drives(name) {
        // A whole word, or the value of a long option: `--target-directory=/c`.
        let (option, word) = match text.split_once('=') {
            Some((option, value)) if option.starts_with("--") => (Some(option), value),
            _ => (None, text),
        };
        if let [b'/', letter] | [b'/', letter, b'/'] = word.as_bytes()
            && letter.is_ascii_alphabetic()
        {
            let drive = cash_win32::path::render(&cash_win32::path::accept_path(word));
            return option
                .map_or_else(|| drive.clone(), |option| format!("{option}={drive}"))
                .into();
        }
    }
    cash_win32::path::windows_argument(text).map_or_else(|| arg.clone(), OsString::from)
}

/// Whether the invocation is asking for help or a version rather than doing work.
///
/// Those outputs are prose, not paths, and some argument parsers exit the process while
/// printing them — which would strand the text in the capture file. Cheaper to skip.
fn asks_for_help(args: &[OsString]) -> bool {
    args.iter()
        .any(|a| a == "--help" || a == "--version" || a == "-h")
}

/// Run a bundled utility with its standard output re-rendered in cash's canonical path
/// spelling (D3).
///
/// If the capture itself fails — no writable temp directory, say — the utility still
/// runs, just without the rendering. A wrong separator is a nuisance; refusing to run
/// `mktemp` is a broken shell.
fn run_rendering_paths(func: BundledFn, argv: Vec<OsString>) -> i32 {
    let name = tool_name(&argv);
    match cash_win32::stdio::with_captured_stdout(|| func(argv.clone())) {
        Ok((code, captured)) => {
            let rendered = cash_win32::stdio::render_paths(&captured);
            let _ = cash_win32::stdio::write_stdout(&rendered);
            code
        }
        Err(CaptureError::NotRun(_)) => func(argv),
        Err(CaptureError::Lost(_, error)) => output_lost(&name, &error),
    }
}

/// The tool's name, for a message about it.
fn tool_name(argv: &[OsString]) -> String {
    argv.first()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// A tool ran, and its output could not be read back to pass on: said, and not run again
/// (BIN-07), status 1.
fn output_lost(name: &str, error: &std::io::Error) -> i32 {
    eprintln!("{name}: could not pass its output on: {error}");
    1
}

/// Run a bundled `uname` with its nodename unified to cash's canonical hostname spelling.
fn run_unified_uname(func: BundledFn, argv: Vec<OsString>) -> i32 {
    let name = tool_name(&argv);
    match cash_win32::stdio::with_captured_stdout(|| func(argv.clone())) {
        Ok((code, captured)) => {
            if let Some(target) = cash_win32::process::computer_name() {
                let text = String::from_utf8_lossy(&captured);
                let unified = if let Some(dns) = cash_win32::process::dns_hostname() {
                    text.replace(&dns, &target)
                } else {
                    text.into_owned()
                };
                let _ = cash_win32::stdio::write_stdout(unified.as_bytes());
            } else {
                let _ = cash_win32::stdio::write_stdout(&captured);
            }
            code
        }
        Err(CaptureError::NotRun(_)) => func(argv),
        Err(CaptureError::Lost(_, error)) => output_lost(&name, &error),
    }
}

fn exit_code(code: ExecutionExitCode) -> i32 {
    u8::from(code).into()
}

/// Returns the path to the running cash executable (cached).
fn self_exe() -> Option<&'static PathBuf> {
    SELF_EXE
        .get_or_init(|| std::env::current_exe().ok())
        .as_ref()
}

/// Help/usage content provider for the shim builtin. The shell calls this for
/// `help <name>`, `type <name>`, etc.
#[expect(
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "signature dictated by cash_core::builtins::CommandContentFunc"
)]
fn shim_content(
    name: &str,
    content_type: ContentType,
    _options: &ContentOptions,
) -> Result<String, cash_core::Error> {
    match content_type {
        // Ended by a newline, as every other builtin's is: `help -d cd cat` printed
        // `cat - bundled command` with the next prompt or line glued on.
        ContentType::ShortDescription => Ok(format!("{name} - bundled command\n")),
        // The tool's own `--help`, so that `help cat` lists its options without cash
        // copying them. It named the internal dispatch once, as `brush --invoke-bundled
        // cat` (ARCH-09), and then only pointed at `cat --help`.
        ContentType::DetailedHelp | ContentType::ManPage => {
            Ok(own_help(name).unwrap_or_else(|| {
                format!(
                    "{name} - bundled command: cash carries it, and `{name} --help` describes it\n"
                )
            }))
        }
        // `help -s` takes the usage line from the help above.
        ContentType::ShortUsage => Ok(String::new()),
    }
}

/// What the bundled tool `name` prints for `--help`, or for `-h` when it takes no long
/// options (`ping`), run as `cash --invoke-bundled NAME --help` runs it.
fn own_help(name: &str) -> Option<String> {
    let exe = self_exe()?;
    ["--help", "-h"].iter().find_map(|flag| {
        // The help text depends on nothing of the shell's; the process's environment is
        // as good as any.
        let output = cash_win32::spawn::spawn(
            std::process::Command::new(exe)
                .args([DISPATCH_FLAG, name, flag])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null()),
        )
        .and_then(std::process::Child::wait_with_output)
        .ok()?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success() && !text.trim().is_empty()).then_some(text)
    })
}

/// Builtin execute function shared by all bundled commands. Looks up the
/// invoked name from `context.command_name` and re-executes the running
/// cash binary as `cash <DISPATCH_FLAG> <name> <args>`.
///
/// Reuses the same entry point the `command` builtin uses (see
/// `cash-builtins/src/command.rs`): constructs a [`commands::SimpleCommand`]
/// whose `command_name` is the absolute cash exe path. Because that contains
/// a path separator, `SimpleCommand::execute` routes directly to the
/// external-execution path, bypassing the builtin/function lookup that would
/// otherwise re-enter this very shim.
///
/// `use_functions = false` is defensive: even though the path-separator
/// branch already skips function dispatch, we don't want a hypothetical
/// refactor of `SimpleCommand` to silently break us.
//
// The shim waits for its child before returning, as a builtin returns a finished result.
// A bundled stage in the middle of a pipeline still runs alongside the others, as every
// builtin stage of a pipeline runs in a task of its own (`yes | head -1` ends), and
// `kill %1` reaches its process through the job's job object, not a process group, which
// Windows does not have. Two notes from brush said otherwise; both were checked on
// 2026-10-04 and were no longer so.
fn shim_spawn<SE: ShellExtensions>(
    context: ExecutionContext<'_, SE>,
    args: Vec<CommandArg>,
    process_group_id: Option<i32>,
) -> BoxFuture<'_, Result<cash_core::ExecutionSpawnResult, cash_core::Error>> {
    Box::pin(async move {
        let exe_path = if let Some(p) = self_exe() {
            p.to_string_lossy().into_owned()
        } else {
            let _ = writeln!(
                context.stderr(),
                "cash: cannot determine path to running executable"
            );
            return Ok(cash_core::ExecutionSpawnResult::Completed(
                ExecutionExitCode::CannotExecute.into(),
            ));
        };

        // Build the argv for the spawned cash process. `SimpleCommand::args[0]` is
        // dropped by the external-execution path (argv[0] of the spawned
        // process comes from `cmd.argv0` below), so a placeholder suffices;
        // args[1..] become the spawned process's argv[1..]. The caller's
        // `args[0]` is the bundled name by builtin-dispatch convention — we
        // replace it with an explicit `<name>` after `DISPATCH_FLAG` so the
        // child's dispatcher sees it in a fixed slot.
        let bundled_name = context.command_name.clone();
        let mut child_args: Vec<CommandArg> = Vec::with_capacity(args.len() + 2);
        child_args.push(CommandArg::String(String::new())); // args[0], dropped
        child_args.push(CommandArg::String(DISPATCH_FLAG.into()));
        child_args.push(CommandArg::String(bundled_name.clone()));
        child_args.extend(args.into_iter().skip(1));

        let mut cmd = commands::SimpleCommand::new(
            commands::ShellForCommand::ParentShell(context.shell),
            context.params,
            exe_path,
            child_args,
        );
        cmd.use_functions = false;
        // Override the spawned process's argv[0] so tools that report errors
        // via their own argv[0] (uutils' `uucore::util_name()` reads
        // `std::env::args_os()[0]` into a LazyLock at first use) render as
        // `<name>:` rather than `cash:`. Without this the child sees the
        // cash exe path as argv[0] and misattributes errors.
        cmd.argv0 = Some(bundled_name);
        cmd.process_group_id = process_group_id;

        cmd.execute().await
    })
}

fn shim_execute<SE: ShellExtensions>(
    context: ExecutionContext<'_, SE>,
    args: Vec<CommandArg>,
) -> BoxFuture<'_, Result<cash_core::ExecutionResult, cash_core::Error>> {
    Box::pin(async move {
        let spawn_result = shim_spawn(context, args, None).await?;
        let wait_result = spawn_result.wait().await?;
        Ok(wait_result.into())
    })
}

/// Constructs a [`Registration`] for the bundled-shim builtin of `name`; per-name
/// dispatch happens via `context.command_name` at execution time.
fn shim_registration<SE: ShellExtensions>(name: &str) -> Registration<SE> {
    Registration {
        execute_func: shim_execute::<SE>,
        spawn_func: Some(shim_spawn::<SE>),
        content_func: shim_content,
        disabled: false,
        special_builtin: false,
        declaration_builtin: false,
        substitution_pipes: SUBSTITUTION_PIPES.contains(&name),
        command_operand: command_operand_of(name),
        // A bundled tool is a process of its own, writing its output itself.
        streams_output: true,
        // Its pid is the one `$!` is.
        may_start_commands: true,
    }
}

/// How the shell finds the command among the words of a bundled tool that runs one
/// (D81): `env` and `timeout`, through the parsing the MSYS2 relay uses.
fn command_operand_of(name: &str) -> Option<cash_core::builtins::CommandOperandFinder> {
    #[cfg(feature = "bundled-coreutils")]
    {
        match name {
            "env" => return Some(|words| coreutils_command_operand("env", words)),
            "timeout" => return Some(|words| coreutils_command_operand("timeout", words)),
            _ => {}
        }
    }
    let _ = name;
    None
}

/// The index among `words`, the words after `tool`'s name, of the command `tool` runs:
/// `None` when it runs none, or an `env -S` string holds it in words the shell never saw.
#[cfg(feature = "bundled-coreutils")]
fn coreutils_command_operand(tool: &str, words: &[String]) -> Option<usize> {
    let argv: Vec<OsString> = std::iter::once(OsString::from(tool))
        .chain(words.iter().map(OsString::from))
        .collect();
    let operand = cash_coreutils_builtins::command_operand(&argv)?;
    if operand.args.len() != argv.len() {
        return None;
    }
    operand.index.checked_sub(1)
}

/// The bundled tools that open a file they are to write as a pipe may be opened, when it
/// is a `>(...)`: cash's own `crates/cash-uutils`, see its README (D17). Every other
/// one opens it as a new file, which a named pipe does not allow, and is handed a temp file
/// instead.
const SUBSTITUTION_PIPES: &[&str] = &["tee", "sort", "uniq", "shuf"];

/// Registers a shim builtin for every name in the installed bundled-command
/// registry.
///
/// Uses `register_builtin_if_unset` so the shell's own builtins (echo, printf,
/// true, false, etc.) win on conflict.
pub fn register_shims<SE: ShellExtensions>(shell: &mut cash_core::Shell<SE>) {
    let Some(registry) = REGISTRY.get() else {
        return;
    };
    for name in registry.keys() {
        shell.register_builtin_if_unset(name.clone(), shim_registration::<SE>(name));
    }
}

#[cfg(test)]
mod drive_operands {
    use super::*;

    #[test]
    fn a_bare_drive_is_its_root_to_the_tools_that_take_directories() {
        let given = |name: &str, arg: &str| file_operand(name, &OsString::from(arg));
        for name in ["cp", "mkdir", "df", "realpath"] {
            assert_eq!(given(name, "/c"), "C:/", "{name}");
            assert_eq!(given(name, "/e/"), "E:/", "{name}");
            assert_eq!(given(name, "/c/x"), "C:/x", "{name}");
        }
        assert_eq!(
            given("cp", "--target-directory=/d"),
            "--target-directory=D:/"
        );
        // A name, not a drive; and MSYS's escape for a literal `/c`.
        for (arg, same) in [
            ("c", "c"),
            ("/cd", "/cd"),
            ("/", "/"),
            ("a=/c", "a=/c"),
            ("//c", "/c"),
        ] {
            assert_eq!(given("cp", arg), same, "{arg}");
        }
        // No whole drive to what removes, and no path in what is text.
        for name in ["rm", "rmdir", "unlink", "paste", "csplit", "shuf"] {
            assert_eq!(given(name, "/c"), "/c", "{name}");
        }
    }
}
