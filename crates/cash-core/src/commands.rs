//! Command execution

use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    fmt::Display,
    path::{Path, PathBuf},
    process::Stdio,
};

use cash_parser::ast;
use itertools::Itertools;
use sys::commands::{CommandExt, CommandFdInjectionExt, CommandFgControlExt};

use crate::{
    ErrorKind, ExecutionControlFlow, ExecutionExitCode, ExecutionParameters, ExecutionResult,
    Shell, ShellFd, builtins, error, escape,
    extensions::{self, ShellExtensions},
    functions,
    interp::{self, ProcessGroupPolicy},
    openfiles::{self, OpenFile, OpenFiles},
    pathsearch, processes,
    results::ExecutionSpawnResult,
    sys, trace_categories, traps,
};

/// Encapsulates the result of waiting for a command to complete.
pub enum CommandWaitResult {
    /// The command completed.
    CommandCompleted(ExecutionResult),
    /// The command was stopped before it completed.
    CommandStopped(ExecutionResult, processes::ChildProcess),
}

/// Represents the context for executing a command.
pub struct ExecutionContext<'a, SE: ShellExtensions = extensions::DefaultShellExtensions> {
    /// The shell in which the command is being executed.
    pub shell: &'a mut Shell<SE>,
    /// The name of the command being executed.
    pub command_name: String,
    /// The parameters for the execution.
    pub params: ExecutionParameters,
}

/// A builtin's standard error that puts the location before its messages
/// ([`ExecutionContext::error_stream`]). It writes a line once it is whole, and what is
/// left when it is dropped.
pub struct ErrorStream {
    file: crate::output::AfterOutput,
    prefix: String,
    name: String,
    line: Vec<u8>,
}

impl ErrorStream {
    fn write_line(&mut self) -> std::io::Result<()> {
        let line = std::mem::take(&mut self.line);
        let message = line
            .strip_prefix(self.name.as_bytes())
            .filter(|rest| !rest.starts_with(b"usage:"));
        if message.is_some() {
            std::io::Write::write_all(&mut self.file, self.prefix.as_bytes())?;
        }
        std::io::Write::write_all(&mut self.file, &line)
    }

    /// Writes `message` as a line of its own, the location before it but not the
    /// builtin's name, as Bash's `file_error` writes `./x: No such file or directory`.
    ///
    /// # Errors
    ///
    /// When standard error cannot be written.
    pub fn write_unnamed(&mut self, message: &str) -> std::io::Result<()> {
        if !self.line.is_empty() {
            self.write_line()?;
        }
        std::io::Write::write_all(&mut self.file, self.prefix.as_bytes())?;
        std::io::Write::write_all(&mut self.file, message.as_bytes())?;
        std::io::Write::write_all(&mut self.file, b"\n")
    }
}

impl std::io::Write for ErrorStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        for piece in buf.split_inclusive(|&byte| byte == b'\n') {
            self.line.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                self.write_line()?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.line.is_empty() {
            self.write_line()?;
        }
        std::io::Write::flush(&mut self.file)
    }
}

impl Drop for ErrorStream {
    fn drop(&mut self) {
        let _ = std::io::Write::flush(self);
    }
}

impl<SE: ShellExtensions> ExecutionContext<'_, SE> {
    /// Returns the standard input file; usable with `read!` et al. What the builtin's
    /// standard output gathered is written before each read (`crate::output`).
    pub fn stdin(&self) -> impl std::io::Read + 'static {
        self.params.stdin(self.shell)
    }

    /// Returns the standard output file; usable with `write!` et al. A builtin's output
    /// is gathered into larger writes (`crate::output`); `flush` writes it at once.
    pub fn stdout(&self) -> impl std::io::Write + 'static {
        self.params.stdout(self.shell)
    }

    /// Returns the standard error file; usable with `write!` et al. What the builtin's
    /// standard output gathered is written before each write (`crate::output`).
    pub fn stderr(&self) -> impl std::io::Write + 'static {
        self.params.stderr_after_output(self.shell)
    }

    /// Standard error for a builtin of Bash's own to report through, as Bash's
    /// `builtin_error` does: a line that begins with the builtin's name gets the
    /// location first, `script.sh: line 3: cd: /x: No such file or directory`, the
    /// location red on a terminal. Its `usage:` line, and anything else, are written as
    /// they are.
    pub fn error_stream(&self) -> ErrorStream {
        let file = self.params.stderr(self.shell);
        let prefix = self.shell.error_prefix();
        let prefix = if self.shell.colours(&file) {
            format!("\x1b[31m{prefix}\x1b[39m")
        } else {
            prefix
        };
        ErrorStream {
            file: crate::output::AfterOutput::new(file, self.params.output.clone()),
            prefix,
            name: format!("{}: ", self.command_name),
            line: Vec::new(),
        }
    }

    /// What tells a builtin that may run long that it is to stop ([`StopToken`]): a
    /// Ctrl-C at the keyboard, for one in the foreground; `kill` of the background job it
    /// runs in, for one started with `&`.
    pub fn stop_token(&self) -> StopToken {
        self.params.stop_token()
    }

    /// Ends a builtin that stopped because its [`StopToken`] asked: a Ctrl-C is acted on
    /// as between commands (the trap on `INT` runs, or the script ends and the prompt's
    /// line is abandoned); a background job `kill` ended ends as `kill` said.
    ///
    /// # Errors
    ///
    /// The interrupt itself, where no trap takes it.
    pub async fn stopped(&mut self) -> Result<ExecutionResult, error::Error> {
        if !self.params.is_asynchronous() && cash_win32::console::take_interrupt() {
            // As for a program Ctrl-C ended in Bash: the trap runs, and unless it left
            // (`exit`, `return`), the command's status is SIGINT's.
            let trapped = self.shell.interrupt(&self.params).await?;
            if !trapped.is_normal_flow() {
                return Ok(trapped);
            }
        }
        Ok(ExecutionResult::new(130))
    }

    /// Returns the file descriptor with the given number. Returns `None`
    /// if the file descriptor is not open.
    ///
    /// # Arguments
    ///
    /// * `fd` - The file descriptor number to retrieve.
    pub fn try_fd(&self, fd: ShellFd) -> Option<openfiles::OpenFile> {
        self.params.try_fd(self.shell, fd)
    }

    /// Makes the descriptors this command's own redirections set or closed the shell's, as
    /// `exec` with no command does; the redirections of the commands around it stay
    /// theirs.
    pub fn make_own_redirections_permanent(&mut self) {
        interp::make_redirections_permanent(self.shell, &self.params);
    }

    /// Iterates over all open file descriptors.
    pub fn iter_fds(&self) -> impl Iterator<Item = (ShellFd, openfiles::OpenFile)> {
        self.params.iter_fds(self.shell)
    }
}

/// Whether a builtin that may run long is to stop ([`ExecutionContext::stop_token`]).
///
/// The shell hears a Ctrl-C while a builtin of its own runs, and acts on it before the
/// next command; a builtin that did not ask went on to its end, so `grep -r` over a large
/// tree did not stop, and a second Ctrl-C, which Windows takes, ended the shell. Each
/// builtin that may run long asks between pieces of work, a file of a walk or a block of
/// a read ([`StopToken::reader`]), and ends with [`ExecutionContext::stopped`]. A copy
/// can go where the context cannot: a walk, a thread.
#[derive(Clone, Debug)]
pub struct StopToken {
    background: bool,
    job_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicI32>>,
}

impl StopToken {
    /// The token of a command run under parameters with these.
    pub(crate) const fn new(
        background: bool,
        job_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicI32>>,
    ) -> Self {
        Self {
            background,
            job_cancel,
        }
    }

    /// A token that never asks, for code run outside a command.
    pub const fn never() -> Self {
        Self {
            background: true,
            job_cancel: None,
        }
    }

    /// Whether the builtin is to stop now: a Ctrl-C, or a job's signal that ends the shell
    /// (`kill $$` with no trap), in the foreground; `kill` of its job in the background.
    pub fn requested(&self) -> bool {
        if self.background {
            self.job_cancel
                .as_ref()
                .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::SeqCst) != 0)
        } else {
            cash_win32::console::interrupt_pending() || crate::traps::fatal_signal_pending()
        }
    }

    /// `reader`, failing with [`Stopped`] once the builtin is to stop: a read of a large
    /// file or an endless input asks before each block.
    pub fn reader<R: std::io::Read>(&self, reader: R) -> StopReader<R> {
        StopReader {
            inner: reader,
            stop: self.clone(),
        }
    }

    /// `writer`, failing with [`Stopped`] once the builtin is to stop: a coder that has
    /// read its input ahead, for threads of its own, asks at each block it writes.
    pub fn writer<W: std::io::Write>(&self, writer: W) -> StopWriter<W> {
        StopWriter {
            inner: writer,
            stop: self.clone(),
        }
    }
}

/// A writer that fails with [`Stopped`] once its builtin is to stop
/// ([`StopToken::writer`]).
pub struct StopWriter<W> {
    inner: W,
    stop: StopToken,
}

impl<W: std::io::Write> std::io::Write for StopWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.stop.requested() {
            return Err(Stopped::error());
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// A reader that fails with [`Stopped`] once its builtin is to stop
/// ([`StopToken::reader`]).
///
/// It fails rather than end: a tool that took its input for read whole would act on it
/// whole, as gzip, given a file, writes the archive and removes the file. An end there
/// left half an archive and no file.
pub struct StopReader<R> {
    inner: R,
    stop: StopToken,
}

/// The error of a read through a [`StopReader`] once its builtin is to stop: a tool says
/// nothing of it, as a program Ctrl-C ends says nothing.
#[derive(Debug)]
pub struct Stopped;

impl Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped")
    }
}

impl std::error::Error for Stopped {}

impl Stopped {
    /// The error: also what a builtin whose own loop saw the stop token ends with, so the
    /// shell ends it in silence, with 130, as a read through a [`StopReader`] does.
    pub fn error() -> std::io::Error {
        std::io::Error::other(Self)
    }
}

/// Whether `error` is a [`StopReader`]'s or a [`StopWriter`]'s [`Stopped`].
pub fn is_stopped(error: &std::io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Stopped>())
}

impl<R: std::io::Read> std::io::Read for StopReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.requested() {
            return Err(Stopped::error());
        }
        self.inner.read(buf)
    }
}

/// A seek goes through: an archiver reads a file again to store it when compressing
/// it did not shrink it.
impl<R: std::io::Seek> std::io::Seek for StopReader<R> {
    fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(position)
    }
}

impl<R: std::io::BufRead> std::io::BufRead for StopReader<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.stop.requested() {
            return Err(Stopped::error());
        }
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.inner.consume(amount);
    }
}

/// An argument to a command.
#[derive(Clone, Debug)]
pub enum CommandArg {
    /// A simple string argument.
    String(String),
    /// An assignment/declaration; typically treated as a string, but will
    /// be specially handled by a limited set of built-in commands.
    Assignment(ast::Assignment),
}

impl Display for CommandArg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::String(s) => f.write_str(s),
            Self::Assignment(a) => write!(f, "{a}"),
        }
    }
}

impl From<String> for CommandArg {
    fn from(s: String) -> Self {
        Self::String(s)
    }
}

impl From<&String> for CommandArg {
    fn from(value: &String) -> Self {
        Self::String(value.clone())
    }
}

impl CommandArg {
    pub(crate) fn quote_for_tracing(&self) -> Cow<'_, str> {
        match self {
            Self::String(s) => escape::quote_if_needed(s, escape::QuoteMode::SingleQuote),
            Self::Assignment(a) => {
                let mut s = a.name.to_string();
                let op = if a.append { "+=" } else { "=" };
                s.push_str(op);
                s.push_str(&escape::quote_if_needed(
                    a.value.to_string().as_str(),
                    escape::QuoteMode::SingleQuote,
                ));
                s.into()
            }
        }
    }
}

/// Encapsulates a possibly-owned reference to a `Shell` for command execution.
pub enum ShellForCommand<'a, SE: extensions::ShellExtensions> {
    /// The command is run in the same shell as its parent; the provided
    /// mutable reference allows modifying the parent shell.
    ParentShell(&'a mut Shell<SE>),
    /// The command is run in its own owned shell (which is also provided).
    OwnedShell {
        /// The owned shell.
        target: Box<Shell<SE>>,
        /// The parent shell.
        parent: &'a mut Shell<SE>,
    },
}

impl<SE: extensions::ShellExtensions> std::ops::Deref for ShellForCommand<'_, SE> {
    type Target = Shell<SE>;

    fn deref(&self) -> &Self::Target {
        match self {
            ShellForCommand::ParentShell(shell) => shell,
            ShellForCommand::OwnedShell { target, .. } => target,
        }
    }
}

impl<SE: extensions::ShellExtensions> std::ops::DerefMut for ShellForCommand<'_, SE> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            ShellForCommand::ParentShell(shell) => shell,
            ShellForCommand::OwnedShell { target, .. } => target,
        }
    }
}

/// Writes the PowerShell runner script to the temp directory if it is not there yet, and
/// returns its path.
fn ensure_ps_runner() -> Result<PathBuf, error::Error> {
    let runner_path = cash_win32::path::temp_dir().join("cash_ps_runner.ps1");
    if !runner_path.exists() {
        const RUNNER_CONTENT: &str = "\
& ([scriptblock]::Create([System.IO.File]::ReadAllText($env:CASH_PS_SCRIPT))) @args\r\n\
if ($LASTEXITCODE -ne $null) {\r\n\
    exit $LASTEXITCODE\r\n\
} elseif (!$?) {\r\n\
    exit 1\r\n\
} else {\r\n\
    exit 0\r\n\
}\r\n";
        std::fs::write(&runner_path, RUNNER_CONTENT).map_err(|e| {
            error::ErrorKind::FailedToExecuteCommand(runner_path.to_string_lossy().into_owned(), e)
        })?;
    }
    Ok(runner_path)
}

/// The PowerShell found for the `PATH` and directory last asked about, with them: each `.ps1`
/// run walked `PATH` for `pwsh`, then `powershell`, again.
static POWERSHELL_FOUND: std::sync::Mutex<Option<(String, PathBuf, PathBuf)>> =
    std::sync::Mutex::new(None);

/// The PowerShell a script is run by: `pwsh`, else Windows' `powershell`, on `PATH`; found
/// again only when `PATH` or the directory has changed, or the one found has gone.
fn find_powershell_binary<SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
) -> PathBuf {
    let path_var = context
        .shell
        .env()
        .get_str("PATH", context.shell)
        .unwrap_or_default();
    let directory = context.shell.working_dir();
    if let Ok(found) = POWERSHELL_FOUND.lock()
        && let Some((path, dir, exe)) = found.as_ref()
        && **path == *path_var
        && dir == directory
        && exe.is_file()
    {
        return exe.clone();
    }
    let path_entries: Vec<PathBuf> = crate::sys::fs::split_paths(path_var.as_ref()).collect();
    let pathext: Vec<String> = cash_win32::resolve::DEFAULT_PATHEXT
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let found = ["pwsh", "powershell"].into_iter().find_map(|name| {
        cash_win32::resolve::resolve(name, &path_entries, &pathext, directory)
            .map(|d| d.target().to_path_buf())
    });
    let Some(exe) = found else {
        return PathBuf::from("powershell.exe");
    };
    if let Ok(mut remembered) = POWERSHELL_FOUND.lock() {
        *remembered = Some((path_var.into_owned(), directory.to_path_buf(), exe.clone()));
    }
    exe
}

/// What the spawn adds to a command built for a program.
#[derive(Default)]
struct Extras {
    /// The script a PowerShell runner starts, passed as `CASH_PS_SCRIPT`.
    ps_script: Option<String>,
    /// What a `#!/usr/bin/env` line changes in the environment and directory (W32-08).
    env: crate::shebang_env::EnvChanges,
}

fn build_powershell_command<S: AsRef<OsStr>, SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    script: &Path,
    extra_args: &[String],
    args: &[S],
) -> Result<(std::process::Command, Extras), error::Error> {
    let pwsh_bin = find_powershell_binary(context);
    // process state: the shell's spawn layer, which sets the directory and environment.
    let mut c = std::process::Command::new(pwsh_bin);
    c.arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-ExecutionPolicy")
        .arg("Bypass");

    if script
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ps1"))
    {
        c.arg("-File");
        c.arg(script);
        c.args(extra_args);
        c.args(args);
        Ok((c, Extras::default()))
    } else {
        let runner_path = ensure_ps_runner()?;
        c.arg("-File");
        c.arg(runner_path);
        c.args(extra_args);
        c.args(args);
        Ok((
            c,
            Extras {
                ps_script: Some(script.to_string_lossy().into_owned()),
                ..Extras::default()
            },
        ))
    }
}

/// Adds `args` for the native program at `target`, in the command-line encoding that
/// program decodes: Cygwin's for an MSYS2 or Cygwin program, which Git's `usr/bin` tools
/// are, and the Microsoft C runtime's, which `Command::args` writes, for the rest.
fn push_native_args<S: AsRef<OsStr>>(
    c: &mut std::process::Command,
    target: &Path,
    args: &[S],
    unix_paths: bool,
) {
    let args = windows_program_args(unix_paths, Some(target), args);
    cash_win32::msys::add_args(c, Some(target), &args);
}

/// `args` as the Windows program at `target` is to get them: under `unixpaths` (D82), the
/// `/c/...` paths among them in Windows' spelling, as MSYS hands them to a Windows program
/// (`cash_win32::path::windows_argument`); as written to a program that reads `/c/` itself,
/// an MSYS one or cash. Every Windows program cash starts gets its arguments from here.
fn windows_program_args<S: AsRef<OsStr>>(
    unix_paths: bool,
    target: Option<&Path>,
    args: &[S],
) -> Vec<OsString> {
    let converts = unix_paths && !target.is_some_and(reads_unix_paths);
    let mut args: Vec<OsString> = args
        .iter()
        .map(|arg| {
            let arg = arg.as_ref();
            converts
                .then(|| arg.to_str().and_then(cash_win32::path::windows_argument))
                .flatten()
                .map_or_else(|| arg.to_owned(), OsString::from)
        })
        .collect();
    if target.is_some_and(cash_win32::cmd::is_cmd) {
        cash_win32::cmd::switches_as_written_for_git_bash(&mut args);
    }
    args
}

/// A variable's value as a child gets it (D82): under `unixpaths`, `HOME`, `PWD` and
/// `OLDPWD` in Windows' spelling, as `PATH` is (D5). `/`, the root of the shell's drive as
/// the mode spells it (D83), is that root, `C:/`; a cash (`own`) keeps `/`, to spell its
/// start so.
fn child_value(
    shell: &Shell<impl extensions::ShellExtensions>,
    own: bool,
    name: &str,
    value: String,
) -> String {
    if !shell.options().unix_paths || !matches!(name, "HOME" | "PWD" | "OLDPWD") {
        return value;
    }
    if value == "/" {
        return if own {
            value
        } else {
            cash_win32::path::render(&cash_win32::path::drive_root(shell.working_dir()))
        };
    }
    cash_win32::path::render(&cash_win32::path::accept_path(&value))
}

/// Whether the program at `target` reads a `/c/x` argument itself: an MSYS program, which
/// its runtime translates, or cash, whose shell and bundled tools take it (D3).
fn reads_unix_paths(target: &Path) -> bool {
    cash_win32::msys::is_msys_program(target) || is_own_executable(target.as_os_str())
}

/// The command processor a batch file runs in: the shell's `COMSPEC`, as the batch file's
/// other variables are the shell's, or `cmd.exe`.
fn comspec(shell: &Shell<impl extensions::ShellExtensions>) -> PathBuf {
    shell
        .env_str("COMSPEC")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || PathBuf::from("cmd.exe"),
            |value| PathBuf::from(value.as_ref()),
        )
}

fn build_batch_command<S: AsRef<OsStr>>(
    comspec: PathBuf,
    command_name: &str,
    argv0: &str,
    args: &[S],
) -> std::process::Command {
    use std::os::windows::process::CommandExt as _;

    // process state: the shell's spawn layer, which sets the directory and environment.
    let mut c = std::process::Command::new(comspec);
    c.arg0(argv0);
    c.arg("/d").arg("/s").arg("/c");

    let string_args: Vec<String> = args
        .iter()
        .map(|a| a.as_ref().to_string_lossy().into_owned())
        .collect();
    // `cmd` reads `/` as a switch character, so `./showargs.cmd .` would run the command
    // `.` with the switch `/showargs.cmd`. Hand it the same path with backslashes; the
    // spelling stays relative, so `%0` and `%~dp0` still name the script.
    let command_name = command_name.replace('/', "\\");
    let inner = cash_win32::cmd::escape_words_for_cmd(
        std::iter::once(command_name.as_str()).chain(string_args.iter().map(String::as_str)),
    );
    c.raw_arg(format!("\"{inner}\""));
    c
}

/// The script's name as its interpreter is handed it: as it was typed, as the kernel hands
/// it, so `./s` stays `./s` for `$0` and `sys.argv[0]`, and the interpreter starts in the
/// shell's directory. The shell has made it absolute by now (D10), and a path spelled
/// whole or found on `PATH` is given in cash's spelling (D3), `/c/...` under `unixpaths`
/// (D82); `PATH`'s join left a `\` in it.
fn script_as_named<SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    script: &Path,
) -> String {
    let typed = context.command_name.as_str();
    if typed.contains(['/', '\\'])
        && !typed.starts_with(['/', '\\'])
        && !cash_win32::path::is_absolute(Path::new(typed))
        && context.shell.absolute_path(Path::new(typed)) == script
    {
        typed.to_string()
    } else {
        context.shell.shown_path(script)
    }
}

fn build_shebang_command<S: AsRef<OsStr>, SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    interpreter: &str,
    shebang_args: &[String],
    line: &str,
    script: &Path,
    argv0: &str,
    args: &[S],
) -> Result<(std::process::Command, Extras), error::Error> {
    let named = script_as_named(context, script);
    let crate::shebang_env::Interpreter {
        command: interpreter,
        args: shebang_args,
        changes,
    } = crate::shebang_env::interpreter(interpreter, shebang_args, line)
        .map_err(|e| error::ErrorKind::EnvShebang(interpreter.to_string(), e))?;
    // `env PATH=… cmd` looks the command up in the PATH it sets.
    let path_var = match changes
        .assignments
        .iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
    {
        Some((_, value)) => value.clone(),
        None => context
            .shell
            .env()
            .get_str("PATH", context.shell)
            .unwrap_or_default()
            .into_owned(),
    };
    let path_entries: Vec<PathBuf> =
        crate::sys::fs::split_paths_preserving_empty(path_var.as_str()).collect();
    let pathext = context.shell.pathext();

    let resolved = cash_win32::resolve::resolve_interpreter(
        &interpreter,
        &shebang_args,
        &path_entries,
        &pathext,
        context.shell.working_dir(),
    );

    let Some((dispatch, extra_args)) = resolved else {
        return Err(error::ErrorKind::CommandNotFound(interpreter).into());
    };

    let (command, extras) = match dispatch {
        cash_win32::resolve::Dispatch::Exit(code) => {
            let own = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cash.exe"));
            // process state: cash re-entering itself, in the shell's directory and environment.
            let mut c = std::process::Command::new(own);
            c.arg("-c").arg(format!("exit {code}"));
            Ok((c, Extras::default()))
        }
        cash_win32::resolve::Dispatch::PowerShell(_) => {
            let args = windows_program_args(context.shell.options().unix_paths, None, args);
            build_powershell_command(context, script, &extra_args, &args)
        }
        cash_win32::resolve::Dispatch::Batch(ref batch_target) => {
            use std::os::windows::process::CommandExt as _;

            // process state: the shell's spawn layer, which sets the directory and environment.
            let mut c = std::process::Command::new(comspec(context.shell));
            c.arg0(argv0);
            c.arg("/d").arg("/s").arg("/c");

            let mut words = vec![batch_target.to_string_lossy().into_owned()];
            words.extend(extra_args.iter().cloned());
            words.push(named);
            let unix_paths = context.shell.options().unix_paths;
            words.extend(
                windows_program_args(unix_paths, Some(batch_target), args)
                    .iter()
                    .map(|arg| arg.to_string_lossy().into_owned()),
            );
            let inner = cash_win32::cmd::escape_words_for_cmd(words.iter().map(String::as_str));
            c.raw_arg(format!("\"{inner}\""));
            Ok((c, Extras::default()))
        }
        cash_win32::resolve::Dispatch::Native(ref target) => {
            // process state: the shell's spawn layer, which sets the directory and environment.
            let mut c = std::process::Command::new(target);
            c.arg0(argv0);
            // `#!/bin/sh` runs cash in POSIX mode, as it runs Bash (the user, 2026-10-04).
            if is_own_executable(target.as_os_str())
                && Path::new(&interpreter)
                    .file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case("sh"))
            {
                c.arg("--posix");
            }
            let unix_paths = context.shell.options().unix_paths;
            push_native_args(&mut c, target, &extra_args, unix_paths);
            push_native_args(&mut c, target, &[named], unix_paths);
            push_native_args(&mut c, target, args, unix_paths);
            Ok((c, Extras::default()))
        }
        cash_win32::resolve::Dispatch::Shebang { .. } => {
            // process state: the shell's spawn layer, which sets the directory and environment.
            let mut c = std::process::Command::new(script);
            c.arg0(argv0);
            c.args(args);
            Ok((c, Extras::default()))
        }
    }?;
    Ok((
        command,
        Extras {
            env: changes,
            ..extras
        },
    ))
}

/// The process that runs cash's own command for `command_name`, which is no file.
///
/// A path that names a cash command, `which`'s (`C:/…/cash.exe/ls`, ROADMAP item 12) or a
/// Unix system tool's (`/bin/rm`), runs that command, as when typed. So does a bundled
/// tool's name (D48): `exec mktemp` searched PATH and ran Git's GNU `mktemp`, whose `/tmp`
/// name cash's other tools cannot open (shunit2). The bundled tools are the builtins run as
/// a process of their own (`spawn_func`), started here at once; another command named by a
/// path re-enters cash. `enable -n` gives a name back to PATH.
fn cash_tool_command<S: AsRef<OsStr>, SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    command_name: &str,
    args: &[S],
) -> Option<std::process::Command> {
    let by_path = command_name.contains(['/', '\\']);
    let tool = if by_path {
        crate::pathsearch::tool_named_by_path(context.shell, command_name)?
    } else {
        command_name.to_owned()
    };
    let bundled = context
        .shell
        .builtins()
        .get(&tool)
        .is_some_and(|b| b.spawn_func.is_some() && !b.disabled);
    if bundled && let Ok(own) = std::env::current_exe() {
        // process state: the shell's spawn layer sets the directory and environment.
        let mut c = std::process::Command::new(&own);
        c.args(["--invoke-bundled", tool.as_str()]);
        push_native_args(&mut c, &own, args, false);
        return Some(c);
    }
    by_path.then(|| {
        let mut command = cash_win32::path::reentry_command(&tool);
        command.args(args);
        command
    })
}

fn build_windows_command<S: AsRef<OsStr>, SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    command_name: &str,
    argv0: &str,
    args: &[S],
) -> Result<(std::process::Command, Extras), error::Error> {
    // A program named by a path cash reads (D3), `/c/x` too, which `exec` hands on as
    // typed, and `command -v` gives under `unixpaths` (D82).
    let accepted = cash_win32::path::accept_path(command_name);
    let path = accepted.as_path();
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let joined = context.shell.working_dir().join(path);
        if joined.is_file() {
            joined
        } else {
            path.to_path_buf()
        }
    };

    // A bare `sh`, `bash` or `cash` is cash itself, as every other way of running it is
    // (D7, §4 row 17): `exec bash` passed the name on, and `Command::new` found Git's.
    let candidate = match std::env::current_exe() {
        Ok(own)
            if !command_name.contains(['/', '\\'])
                && crate::pathsearch::runs_cash_itself(command_name) =>
        {
            own
        }
        _ => candidate,
    };

    if !candidate.is_file()
        && let Some(command) = cash_tool_command(context, command_name, args)
    {
        return Ok((command, Extras::default()));
    }

    let path_var = context
        .shell
        .env()
        .get_str("PATH", context.shell)
        .unwrap_or_default();
    let entries: Vec<PathBuf> =
        crate::sys::fs::split_paths_preserving_empty(path_var.as_ref()).collect();

    // A bare name is looked for on the shell's PATH, as the shell looks for a command, so a
    // script without an extension runs by its `#!` line: `exec rbenv---version`, one of
    // rbenv's own commands, was not found, as Windows' search finds programs alone.
    let candidate = if !candidate.is_file() && !command_name.contains(['/', '\\']) {
        crate::pathsearch::resolve_command(&entries, command_name, &context.shell.pathext())
            .filter(|found| found.is_file())
            .unwrap_or(candidate)
    } else {
        candidate
    };

    if !candidate.is_file() {
        // A bare name, as `exec grep` passes: `Command::new` searches PATH for it, so
        // search the shell's PATH too, to know which encoding its arguments need.
        let target = cash_win32::msys::locate(
            OsStr::new(command_name),
            &entries,
            &context.shell.pathext(),
            context.shell.working_dir(),
        );
        // process state: the shell's spawn layer, which sets the directory and environment.
        let mut c = std::process::Command::new(command_name);
        c.arg0(argv0);
        let args =
            windows_program_args(context.shell.options().unix_paths, target.as_deref(), args);
        cash_win32::msys::add_args(&mut c, target.as_deref(), &args);
        return Ok((c, Extras::default()));
    }

    match cash_win32::resolve::classify(&candidate) {
        // Started by the file found, in Windows' spelling: the program's own command line
        // begins with it, and `cmd.exe` reads a `/` there as a switch, so
        // `C:/Windows/System32/cmd.exe /c …` failed with "cannot be created".
        cash_win32::resolve::Dispatch::Native(_) => {
            // process state: the shell's spawn layer, which sets the directory and environment.
            let mut c = std::process::Command::new(cash_win32::path::to_backslash(&candidate));
            c.arg0(argv0);
            push_native_args(&mut c, &candidate, args, context.shell.options().unix_paths);
            Ok((c, Extras::default()))
        }
        cash_win32::resolve::Dispatch::Batch(_) => {
            let args =
                windows_program_args(context.shell.options().unix_paths, Some(&candidate), args);
            Ok((
                build_batch_command(comspec(context.shell), command_name, argv0, &args),
                Extras::default(),
            ))
        }
        cash_win32::resolve::Dispatch::PowerShell(_) => {
            let args = windows_program_args(context.shell.options().unix_paths, None, args);
            build_powershell_command(context, &candidate, &[], &args)
        }
        cash_win32::resolve::Dispatch::Shebang {
            interpreter,
            args: shebang_args,
            line,
            script,
        } => build_shebang_command(
            context,
            &interpreter,
            &shebang_args,
            &line,
            &script,
            argv0,
            args,
        ),
        cash_win32::resolve::Dispatch::Exit(code) => {
            let own = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cash.exe"));
            // process state: cash re-entering itself, in the shell's directory and environment.
            let mut c = std::process::Command::new(own);
            c.arg("-c").arg(format!("exit {code}"));
            Ok((c, Extras::default()))
        }
    }
}

/// The variables an external command started by `shell` receives: the exported ones that
/// are set, with `PATH` in the form a Windows program reads.
///
/// # Arguments
///
/// * `shell` - The shell whose environment to export.
pub fn exported_environment(
    shell: &Shell<impl extensions::ShellExtensions>,
) -> Vec<(String, String)> {
    let mut environment = shell
        .env()
        .iter_exported()
        // NOTE: To match bash behavior, we only include exported variables
        // that are set (i.e., have a value). This means a variable that
        // shows up in `declare -p` but has no *set* value will be omitted. An array is
        // not passed either, as Bash passes none; cash passed its first element.
        .filter(|(_, v)| v.value().is_set() && !v.value().is_array())
        .map(|(k, v)| {
            let value = v.value().to_cow_str(shell);

            // cash (D5): PATH goes back to the semicolon-separated Windows form at
            // the process boundary. The shell holds and shows the Unix form so that
            // `IFS=: read -ra dirs <<< "$PATH"` works, but `git.exe` and
            // `terraform.exe` cannot read that — a child handed `/c/tools:/c/bin`
            // finds nothing at all.
            if k.eq_ignore_ascii_case("PATH") {
                return (k.clone(), cash_win32::env::path_to_windows(value.as_ref()));
            }

            (k.clone(), value.into_owned())
        })
        .collect::<Vec<_>>();
    // Two names that differ only in case are one to Windows, and a program gets the value
    // set last: in a fixed order, the spelling inherited from Windows last, so `PATH`
    // and not a script's own exported `path`. In hash order, a program got either.
    environment.sort_by_cached_key(|(name, _)| {
        (
            cash_win32::fold::name_key(name),
            shell.env().is_inherited_spelling(name),
        )
    });
    environment
}

/// The variable through which a cash learns the name it was started by.
///
/// The shell that started it ran it as `bash`, `sh` or `exec -a NAME`: that gives its `$0`,
/// and POSIX mode for `sh`, as Bash takes them from `argv[0]`. Windows gives a program no
/// `argv[0]` of its own, only the first word of
/// its command line, which `std::process::Command` makes the program's path, so
/// `bash -c 'echo $0'` printed cash's path (EXE-12). The cash it reaches drops it, so it
/// goes no further.
pub const ARGV0_VARIABLE: &str = "CASH_ARGV0";

/// The function Bash runs, when it is defined, in place of `command not found`.
pub const NOT_FOUND_HANDLE: &str = "command_not_found_handle";

/// Whether `name` asks for the link this process runs as, by its own name: `find.exe`
/// starting `C:/links/find.exe` again. Never so for `cash.exe` itself.
fn names_this_link(name: &str) -> bool {
    let Ok(own) = std::env::current_exe() else {
        return false;
    };
    let stem = |path: &Path| {
        path.file_stem()
            .map(|stem| cash_win32::fold::name_key(&stem.to_string_lossy()))
    };
    match (stem(&own), stem(Path::new(name))) {
        (Some(own), Some(asked)) => own != "CASH" && own == asked,
        _ => false,
    }
}

/// Whether `program` is this cash's own executable, which learns its `argv[0]` from
/// [`ARGV0_VARIABLE`].
pub fn is_own_executable(program: &OsStr) -> bool {
    let Ok(own) = std::env::current_exe() else {
        return false;
    };
    let program = Path::new(program);
    program == own
        || cash_win32::fold::same_name(
            &program.to_string_lossy().replace('/', "\\"),
            &own.to_string_lossy(),
        )
}

/// Composes a `std::process::Command` to execute the given command. Appropriately
/// configures the command name and arguments, redirections, injected file
/// descriptors, environment variables, etc.
///
/// # Arguments
///
/// * `context` - The execution context in which the command is being composed.
/// * `command_name` - The name of the command to execute.
/// * `argv0` - The value to use for `argv[0]` (may be different from the command).
/// * `args` - The arguments to pass to the command.
/// * `empty_env` - If true, the command will be executed with an empty environment; if false, the
///   command will inherit environment variables marked as exported in the provided `Shell`.
pub fn compose_std_command<S: AsRef<OsStr>, SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    command_name: &str,
    argv0: &str,
    args: &[S],
    empty_env: bool,
) -> Result<std::process::Command, error::Error> {
    let (
        mut cmd,
        Extras {
            ps_script: target_ps_script,
            env: env_changes,
        },
    ) = build_windows_command(context, command_name, argv0, args)?;
    // `#!/usr/bin/env -i` starts from nothing, as `empty_env` does (W32-08).
    let empty_env = empty_env || env_changes.ignore_environment;

    // Use the shell's current working dir, or the one `#!/usr/bin/env -C` names, by its
    // short name where it is too long for Windows to start a program in; and where the
    // directory has been deleted (a script removing its own temporary directory from
    // inside it), the nearest one above it that still exists, since Windows starts no
    // program in a deleted one.
    let dir = match &env_changes.chdir {
        Some(dir) => context.shell.absolute_path(Path::new(dir)),
        None => cash_win32::path::nearest_existing(context.shell.working_dir()),
    };
    let dir = cash_win32::path::process_directory(&dir)
        .map_err(|e| error::ErrorKind::FailedToExecuteCommand(context.command_name.clone(), e))?;
    cmd.current_dir(dir);

    // Start with a clear environment.
    cmd.env_clear();

    // Add in exported variables.
    if !empty_env {
        // D82: under `unixpaths`, the variables the mode spells `/c/...` go to a child in
        // Windows' spelling, as `PATH` does (D5); a drive's root, `/c`, too. An MSYS program
        // spells them back itself, and a cash started so takes the mode and spells them.
        let own = is_own_executable(cmd.get_program());
        for (name, value) in exported_environment(context.shell) {
            let value = child_value(context.shell, own, &name, value);
            cmd.env(name, value);
        }
        // Set _ to the resolved command path for external commands.
        cmd.env("_", command_name);
    }

    // D82: a cash this shell starts gets `unixpaths` from it.
    if context.shell.options().unix_paths {
        cmd.env(crate::spelling::UNIX_PATHS_VARIABLE, "1");
    } else {
        cmd.env_remove(crate::spelling::UNIX_PATHS_VARIABLE);
    }

    if let Some(ps_script) = target_ps_script {
        cmd.env("CASH_PS_SCRIPT", ps_script);
    }

    // `#!/usr/bin/env -u NAME NAME=VALUE`: the unsets, then the assignments, as GNU
    // `env` applies them, and `PATH` in the form a Windows program reads (D5).
    for name in &env_changes.unset {
        cmd.env_remove(name);
    }
    for (name, value) in &env_changes.assignments {
        if name.eq_ignore_ascii_case("PATH") {
            cmd.env(name, cash_win32::env::path_to_windows(value));
        } else {
            cmd.env(name, value);
        }
    }

    // A cash this shell starts for `bash`, `sh` or `exec -a NAME` learns the name, which
    // Windows cannot put in its `argv[0]` (EXE-12). It also tells a cash running as a
    // linked tool (`ls.exe`, D65), whose exe is the link, that it was re-entered rather
    // than run as the tool; so a link asked for by its own name is not told (BIN-09).
    if is_own_executable(cmd.get_program())
        && cmd.get_args().next() != Some(OsStr::new("--invoke-bundled"))
        && !names_this_link(command_name)
    {
        cmd.env(ARGV0_VARIABLE, argv0);
    }

    // Add in exported functions.
    if !empty_env {
        for (func_name, registration) in context.shell.funcs().iter() {
            if registration.is_exported() {
                let var_name = std::format!("BASH_FUNC_{func_name}%%");
                let value = std::format!("() {}", registration.definition().body);
                cmd.env(var_name, value);
            }
        }
    }

    // Redirect stdin, if applicable.
    match context.try_fd(OpenFiles::STDIN_FD) {
        Some(OpenFile::Stdin(_)) | None => (),
        Some(stdin_file) => {
            let as_stdio: Stdio = stdin_file.try_into()?;
            cmd.stdin(as_stdio);
        }
    }

    // Redirect stdout, if applicable.
    match context.try_fd(OpenFiles::STDOUT_FD) {
        Some(OpenFile::Stdout(_)) | None => (),
        Some(stdout_file) => {
            let as_stdio: Stdio = stdout_file.try_into()?;
            cmd.stdout(as_stdio);
        }
    }

    // Redirect stderr, if applicable.
    match context.try_fd(OpenFiles::STDERR_FD) {
        Some(OpenFile::Stderr(_)) | None => {}
        Some(stderr_file) => {
            let as_stdio: Stdio = stderr_file.try_into()?;
            cmd.stderr(as_stdio);
        }
    }

    // Inject any other fds.
    let other_files = context.iter_fds().filter(|(fd, _)| {
        *fd != OpenFiles::STDIN_FD && *fd != OpenFiles::STDOUT_FD && *fd != OpenFiles::STDERR_FD
    });

    if is_own_executable(cmd.get_program())
        && cmd.get_args().next() != Some(OsStr::new("--invoke-bundled"))
    {
        // cash (D26): a cash is handed every descriptor above 2 the shell has open, as a
        // child of Bash inherits them: `sh -c 'echo >&3' 3>&1`, or `exec 4>&1` and a
        // script run later writing to 4. The files are held by the context, open until
        // the command is started (`cash_win32::spawn`).
        let other_files: Vec<_> = other_files.collect();
        let passed: Vec<_> = other_files
            .iter()
            .filter_map(|(fd, file)| file.passable().map(|(handle, kind)| (*fd, handle, kind)))
            .collect();
        cash_win32::spawn::pass(&mut cmd, &passed);
    } else {
        // A native exe cannot be handed fd 3 and up, so only a descriptor this command
        // redirects itself (`tool.exe 3>x`) reaches `inject_fds` and fails loudly.
        // Descriptors the shell merely holds — `exec 3>&1 1>log`, or `{ ...; } 3>x`
        // around the command — are left behind, as the child could not use them anyway.
        let other_files =
            other_files.filter(|(fd, _)| context.params.command_redirected_fds.contains(fd));
        cmd.inject_fds(other_files)?;
    }

    Ok(cmd)
}

/// Represents a simple command to be executed.
pub struct SimpleCommand<'a, SE: extensions::ShellExtensions> {
    /// The shell to run the command in.
    shell: ShellForCommand<'a, SE>,

    /// The execution parameters for the command.
    pub params: ExecutionParameters,

    /// The name of the command to execute.
    pub command_name: String,

    /// The arguments to the command, including the command itself.
    pub args: Vec<CommandArg>,

    /// Whether to consider shell functions when looking up the command name.
    /// If true, shell functions will be checked; if false, they will be ignored.
    pub use_functions: bool,

    /// Optional list of directories to search for external commands. If left
    /// `None`, the default search logic will be used.
    pub path_dirs: Option<Vec<PathBuf>>,

    /// The process group ID to use for externally executed commands. This may be
    /// `None`, in which case the default behavior will be used.
    pub process_group_id: Option<i32>,

    /// Optional override for the `argv[0]` value presented to an externally
    /// spawned process. When `None`, `command_name` is used.
    pub argv0: Option<String>,

    /// Optionally provides a function that can run after execution occurs. Note
    /// that it is *not* invoked if the shell is discarded during the execution
    /// process.
    #[expect(clippy::type_complexity)]
    pub post_execute: Option<fn(&mut Shell<SE>) -> Result<(), error::Error>>,
}

/// Runs `argv` for a builtin that starts commands of its own (`xargs`, `find -exec`,
/// `nohup`), as the shell runs a command that names no function, and waits for it.
///
/// It runs in a copy of the shell, so nothing it does changes the caller's state, and
/// with `params`, which say where its input and output go. Everything else is the shell's:
/// a builtin by its name, or a program found on the shell's `PATH` with its `PATHEXT`
/// (D8), started as the shell starts one — batch files, PowerShell scripts and shebangs
/// dispatched, in the shell's working directory (D10), with its exported environment
/// (D5), contained in a job (D6).
///
/// Before this, each such builtin started its programs through the standard library with
/// the process's directory, environment and `PATH`, so `export` and `cd` did not reach them
/// and `npm` (a `.cmd`) was not found (`REVIEW_REPORT.md` XC-1).
///
/// A command that cannot be found or started is an error, as it is to the shell; the
/// caller reports it in its own words.
pub async fn run_for_builtin<SE: extensions::ShellExtensions>(
    shell: &Shell<SE>,
    params: ExecutionParameters,
    argv: &[String],
) -> Result<ExecutionResult, error::Error> {
    run_for_builtin_exporting(shell, params, argv, &[]).await
}

/// [`run_for_builtin`], in the directory `dir` rather than the shell's own.
///
/// As `find -execdir` runs its command in the directory of each file. The shell's own
/// working directory is left as it is: the command runs in a copy.
///
/// # Errors
///
/// As [`run_for_builtin`]; and when `dir` is not a directory.
pub async fn run_for_builtin_in<SE: extensions::ShellExtensions>(
    shell: &Shell<SE>,
    params: ExecutionParameters,
    argv: &[String],
    dir: &std::path::Path,
) -> Result<ExecutionResult, error::Error> {
    let mut shell = shell.clone();
    shell.set_working_dir(dir)?;
    run_for_builtin(&shell, params, argv).await
}

/// [`run_for_builtin`], with `exported` (name and value) set and exported in the copy of
/// the shell the command runs in, as `xargs --process-slot-var` gives each command its
/// slot.
///
/// # Errors
///
/// As [`run_for_builtin`]; and when a name cannot be a variable.
pub async fn run_for_builtin_exporting<SE: extensions::ShellExtensions>(
    shell: &Shell<SE>,
    params: ExecutionParameters,
    argv: &[String],
    exported: &[(&str, String)],
) -> Result<ExecutionResult, error::Error> {
    let Some(name) = argv.first() else {
        return Ok(ExecutionResult::success());
    };
    let mut shell = shell.clone();
    for (variable, value) in exported {
        let mut value = crate::variables::ShellVariable::new(value.as_str());
        value.export();
        shell.env_mut().set_global(*variable, value)?;
    }
    // A descriptor above 2 that the builtin's own command redirected (`time CMD 3>&2`,
    // `nohup CMD 3>x`) is the builtin's, held around the command it runs as `{ ...; }
    // 3>x` holds one (D26): shellspec's `$SHELLSPEC_TIME ... 3>&2` failed to start its
    // command with "fd redirections".
    let mut params = params;
    params.command_redirected_fds.clear();
    params.own_redirections.clear();
    let mut command = SimpleCommand::new(
        ShellForCommand::ParentShell(&mut shell),
        params,
        name.clone(),
        argv.iter().map(CommandArg::from),
    );
    command.use_functions = false;
    let spawned = command.execute().await?;
    Ok(spawned.wait().await?.into())
}

impl<'a, SE: extensions::ShellExtensions> SimpleCommand<'a, SE> {
    /// Creates a new `SimpleCommand` instance.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell in which to execute the command.
    /// * `params` - The execution parameters for the command.
    /// * `command_name` - The name of the command to execute.
    /// * `args` - The arguments to the command, including the command itself.
    pub fn new<I>(
        shell: ShellForCommand<'a, SE>,
        params: ExecutionParameters,
        command_name: String,
        args: I,
    ) -> Self
    where
        I: IntoIterator<Item = CommandArg>,
    {
        Self {
            shell,
            params,
            command_name,
            args: args.into_iter().collect(),
            use_functions: true,
            path_dirs: None,
            process_group_id: None,
            argv0: None,
            post_execute: None,
        }
    }

    /// Executes the simple command.
    ///
    /// The command may be a builtin, a shell function, or an externally
    /// executed command. This function's implementation is responsible for
    /// dispatching it appropriately according to the context provided.
    #[expect(
        clippy::missing_panics_doc,
        reason = "these unwrap calls should not panic"
    )]
    pub async fn execute(mut self) -> Result<ExecutionSpawnResult, error::Error> {
        // Before anything consults the remembered locations — running a command, `type`,
        // `hash`, `command -v` — they are forgotten if `PATH` or `PATHEXT` has changed.
        self.shell.sync_program_location_cache();

        // cash (ROADMAP item 12): `which ls` prints `C:/…/cash.exe/ls` for a command cash
        // carries, so that `"$(which ls)" -la` can be run, and a script runs `/bin/rm`.
        // Such a path is no file; it names the command, which runs as if typed by name —
        // but never a function, as a path never names one.
        if sys::fs::contains_path_separator(&self.command_name)
            && let Some(tool) = pathsearch::tool_named_by_path(&*self.shell, &self.command_name)
        {
            if let Some(first) = self.args.first_mut() {
                *first = CommandArg::String(tool.clone());
            }
            // `/bin/sh` is cash by the path's name, its `$0`.
            if pathsearch::runs_cash_itself(&tool) && self.argv0.is_none() {
                self.argv0 = Some(std::mem::replace(&mut self.command_name, tool));
            } else {
                self.command_name = tool;
            }
            self.use_functions = false;
        }

        // A command word that starts with `%` names a job, before any function or program
        // of that name, as in Bash: `%1` is `fg %1` (and `%1 &` is `bg %1`, sent here as
        // that), so a script without `set -m` is told there is no job control.
        if self.command_name.starts_with('%')
            && let Some(fg) = self.shell.builtins().get("fg").cloned()
        {
            self.args.insert(0, CommandArg::String("fg".into()));
            self.command_name = "fg".into();
            return self.execute_via_builtin(fg).await;
        }

        // First see if it's the name of a builtin.
        let builtin = self.shell.builtins().get(&self.command_name).cloned();

        // If we're in POSIX mode and found a special builtin (that's not disabled), then invoke it
        // without considering functions.
        if self.shell.options().posix_mode
            && builtin
                .as_ref()
                .is_some_and(|r| !r.disabled && r.special_builtin)
        {
            #[expect(clippy::unwrap_used, reason = "we just checked that builtin is Some")]
            let builtin = builtin.unwrap();
            return self.execute_via_builtin(builtin).await;
        }

        // Assuming we weren't requested not to do so, check if it's the name of
        // a shell function.
        if self.use_functions {
            if let Some(func_registration) =
                self.shell.funcs().get(self.command_name.as_str()).cloned()
            {
                return self.execute_via_function(func_registration).await;
            }
        }

        // If we haven't yet resolved the command name and found a builtin that's not disabled,
        // then invoke it.
        if let Some(builtin) = builtin {
            if !builtin.disabled {
                return self.execute_via_builtin(builtin).await;
            }
        }

        // We still haven't found a command to invoke. We'll need to look for an external command.
        if !sys::fs::contains_path_separator(&self.command_name) {
            // All else failed; if we were given path directories to search, look through them
            // for a match. Otherwise, use our default search logic.
            let path = if let Some(path_dirs) = &self.path_dirs {
                pathsearch::resolve_command(
                    path_dirs,
                    self.command_name.as_str(),
                    &self.shell.pathext(),
                )
            } else {
                self.shell
                    .resolve_command_in_path_using_cache(&self.command_name)
            };

            if let Some(path) = path {
                self.execute_via_external(&path)
            } else {
                // Bash updates $_ even when the command is not found, so mirror
                // that here before reporting the error.
                let last_arg = Self::take_last_arg(&self.args);
                self.shell.update_last_arg_variable(last_arg);

                if let Some(post_execute) = self.post_execute {
                    let _ = post_execute(&mut self.shell);
                }

                // cash: a `command_not_found_handle` function speaks instead of the
                // shell, as in Bash 4 and later, and its status is the command's.
                if let Some(handler) = self.shell.funcs().get(NOT_FOUND_HANDLE).cloned() {
                    return self.run_not_found_handle(handler).await;
                }

                Err(ErrorKind::CommandNotFound(self.command_name).into())
            }
        } else {
            // cash (D3/D8): a command spelled with a path is a path *cash* resolves, so
            // every accepted spelling works here — `/c/tools/x.exe`, `C:/tools/x.exe`,
            // a quoted backslash form.
            //
            // D4 is not in tension with this: it forbids rewriting *arguments*, where
            // cash cannot know which are paths. The command name is unambiguous.
            //
            // This is what makes D37 possible. `starship init bash` emits
            // `eval -- "$('/c/Program Files/starship/bin/starship.exe' init bash ...)"`,
            // and without this the prompt fails with `command not found` on a path that
            // plainly exists.
            let command_name = cash_win32::path::accept_path(&self.command_name);

            self.execute_via_external(command_name.as_path())
        }
    }

    /// Extracts the owned string representation of the last argument of a
    /// command, suitable for recording into `$_`.
    fn take_last_arg(args: &[CommandArg]) -> Option<String> {
        args.last().map(ToString::to_string)
    }

    /// Runs the user's `command_not_found_handle` as Bash runs it: in a subshell, with
    /// the command name and its arguments as the function's own, and its status as the
    /// command's. Checked against Git Bash 5.3: `exit 3` inside it ends the subshell
    /// alone, so the shell goes on and the command's status is 3; a variable it sets
    /// stays in the subshell; a handler that returns 127 is the last word, the shell
    /// prints nothing more.
    async fn run_not_found_handle(
        mut self,
        handler: functions::Registration,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        let mut subshell = self.shell.subshell_that_catches_errors();
        let stderr_params = self.params.clone();
        let context = ExecutionContext {
            shell: &mut subshell,
            command_name: NOT_FOUND_HANDLE.to_owned(),
            params: self.params,
        };
        // The positional parameters are the command name and its arguments: all of
        // `args`, whose first is the command name.
        let outcome = match invoke_shell_function(handler, context, &self.args).await {
            Ok(spawned) => spawned.wait().await.map(ExecutionResult::from),
            Err(error) => Err(error),
        };
        let result = match outcome {
            Ok(result) => result,
            // An interrupt ends the shell the subshell is a part of, too.
            Err(error) if error.is_silent_interrupt() => return Err(error),
            Err(error) => {
                let mut stderr = stderr_params.stderr(&subshell);
                let _ = subshell.display_error(&mut stderr, &error);
                error.into_result(&subshell)
            }
        };
        // The subshell's status, without its requests to exit or leave a loop.
        Ok(ExecutionSpawnResult::Completed(ExecutionResult::from(
            result.exit_code,
        )))
    }

    async fn execute_via_builtin(
        self,
        builtin: builtins::Registration<SE>,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        if let Some(spawn_func) = builtin.spawn_func {
            return self.execute_via_builtin_spawn(spawn_func).await;
        }

        match self.shell {
            ShellForCommand::OwnedShell { target, .. } => {
                Ok(Self::execute_via_builtin_in_owned_shell(
                    *target,
                    self.params,
                    builtin,
                    self.command_name,
                    self.args,
                    self.use_functions,
                ))
            }
            ShellForCommand::ParentShell(..) => {
                self.execute_via_builtin_in_parent_shell(builtin).await
            }
        }
    }

    async fn execute_via_builtin_spawn(
        mut self,
        spawn_func: builtins::CommandSpawnFunc<SE>,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        let last_arg = Self::take_last_arg(&self.args);

        let result = {
            let cmd_context = ExecutionContext {
                shell: &mut self.shell,
                command_name: self.command_name,
                params: self.params,
            };

            spawn_func(cmd_context, self.args, self.process_group_id).await
        };

        // Update $_ after command execution.
        self.shell.update_last_arg_variable(last_arg);

        if let Some(post_execute) = self.post_execute {
            let _ = post_execute(&mut self.shell);
        }

        result
    }

    fn execute_via_builtin_in_owned_shell(
        mut shell: Shell<SE>,
        params: ExecutionParameters,
        builtin: builtins::Registration<SE>,
        command_name: String,
        args: Vec<CommandArg>,
        special: bool,
    ) -> ExecutionSpawnResult {
        let last_arg = Self::take_last_arg(&args);
        let join_handle = tokio::task::spawn_blocking(move || {
            let _lowered = params.lower_if_asynchronous();
            let stage_params = params.clone();
            let cmd_context = ExecutionContext {
                shell: &mut shell,
                command_name,
                params,
            };

            let rt = tokio::runtime::Handle::current();
            let result = rt.block_on(execute_builtin_command(
                &builtin,
                cmd_context,
                args,
                special,
            ));

            // Update $_ after command execution.
            shell.update_last_arg_variable(last_arg);

            stage_result(&shell, &stage_params, result)
        });

        ExecutionSpawnResult::StartedTask(join_handle)
    }

    async fn execute_via_builtin_in_parent_shell(
        self,
        builtin: builtins::Registration<SE>,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        let mut shell = self.shell;
        let last_arg = Self::take_last_arg(&self.args);

        let cmd_context = ExecutionContext {
            shell: &mut shell,
            command_name: self.command_name,
            params: self.params,
        };

        let result =
            execute_builtin_command(&builtin, cmd_context, self.args, self.use_functions).await;

        // Update $_ after command execution.
        shell.update_last_arg_variable(last_arg);

        if let Some(post_execute) = self.post_execute {
            let _ = post_execute(&mut shell);
        }

        let result = result?;

        Ok(result.into())
    }

    async fn execute_via_function(
        self,
        func_registration: functions::Registration,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        // cash: a function with its own shell is a pipeline member, and running it
        // inline meant it finished before the next member was created — so nothing
        // drained the pipe and everything it wrote above the buffer was lost:
        //
        //     f() { seq 1 5000; }; f | wc -l   ->  0      (bash: 5000)
        //
        // Spawned as a task, exactly as a builtin pipeline member already was. The
        // parent-shell case still runs inline: its output is not going into a pipe
        // anybody has to drain, and moving it would lose the caller's variables.
        if let ShellForCommand::OwnedShell { target, .. } = self.shell {
            return Ok(Self::execute_via_function_in_owned_shell(
                *target,
                func_registration,
                self.command_name,
                self.params,
                self.args,
                self.post_execute,
            ));
        }

        let mut shell = self.shell;
        let last_arg = Self::take_last_arg(&self.args);

        let cmd_context = ExecutionContext {
            shell: &mut shell,
            command_name: self.command_name,
            params: self.params,
        };

        // Strip the function name off args.
        let result = invoke_shell_function(func_registration, cmd_context, &self.args[1..]).await;

        // $_ is reset *after* the function body runs, to the last argument of
        // the invocation (or the function name itself if zero args). Any
        // mutations made inside the body are overwritten — this matches bash,
        // where the caller observes only the invocation's last argument.
        shell.update_last_arg_variable(last_arg);

        if let Some(post_execute) = self.post_execute {
            let _ = post_execute(&mut shell);
        }

        result
    }

    /// Run a function pipeline member on its own shell, concurrently with the rest.
    #[expect(
        clippy::type_complexity,
        reason = "the hook's type is the field's; naming it separately would not clarify it"
    )]
    fn execute_via_function_in_owned_shell(
        mut shell: Shell<SE>,
        func_registration: functions::Registration,
        command_name: String,
        params: ExecutionParameters,
        args: Vec<CommandArg>,
        post_execute: Option<fn(&mut Shell<SE>) -> Result<(), error::Error>>,
    ) -> ExecutionSpawnResult {
        let last_arg = Self::take_last_arg(&args);
        // A function in a pipeline runs in a subshell, as `$BASH_SUBSHELL` shows.
        shell.enter_subshell_level();

        let Ok(slot_guard) = crate::jobs::SubshellSlotGuard::try_acquire() else {
            use std::io::Write as _;
            let _ = writeln!(
                params.stderr(&shell),
                "cash: fork: retry: Resource temporarily unavailable"
            );
            return ExecutionSpawnResult::Completed(ExecutionResult::general_error());
        };

        let join_handle = tokio::task::spawn_blocking(move || {
            let _guard = slot_guard;
            let _lowered = params.lower_if_asynchronous();
            let rt = tokio::runtime::Handle::current();
            let stage_params = params.clone();

            let spawned = {
                let cmd_context = ExecutionContext {
                    shell: &mut shell,
                    command_name,
                    params,
                };
                rt.block_on(invoke_shell_function(
                    func_registration,
                    cmd_context,
                    &args[1..],
                ))
            };

            // A function body can itself start a process or a task; wait for whatever it
            // produced so the pipeline sees one finished result.
            let result = match spawned {
                Ok(spawned) => match rt.block_on(spawned.wait()) {
                    Ok(crate::results::ExecutionWaitResult::Completed(result)) => Ok(result),
                    Ok(crate::results::ExecutionWaitResult::Stopped(_)) => {
                        Ok(ExecutionResult::success())
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };

            shell.update_last_arg_variable(last_arg);
            if let Some(post_execute) = post_execute {
                let _ = post_execute(&mut shell);
            }

            stage_result(&shell, &stage_params, result)
        });

        ExecutionSpawnResult::StartedTask(join_handle)
    }

    fn execute_via_external(self, path: &Path) -> Result<ExecutionSpawnResult, error::Error> {
        let mut shell = self.shell;
        let last_arg = Self::take_last_arg(&self.args);

        // cash (D10): a relative path — `./build.exe`, `sub/tool`, a relative `PATH`
        // entry — is the shell's working directory's, which is not the process's: cash
        // never changes its own. Windows resolves a relative program name against the
        // process's directory, so `cd sub && ./tool.exe` ran the `tool.exe` of the directory cash
        // started in, or found none.
        let path = if path.is_relative() {
            shell.absolute_path(path)
        } else {
            path.to_path_buf()
        };
        let path = path.as_path();

        if path.is_file() {
            let dispatch = cash_win32::resolve::classify(path);
            let exit_code = match dispatch {
                cash_win32::resolve::Dispatch::Exit(code) => Some(code),
                cash_win32::resolve::Dispatch::Shebang {
                    ref interpreter,
                    ref args,
                    ref line,
                    ..
                } => {
                    // `true` and `false` are answered here, told without a search of
                    // `PATH`: the start of any other interpreter searches for it.
                    crate::shebang_env::interpreter(interpreter, args, line)
                        .ok()
                        .and_then(|found| {
                            cash_win32::resolve::interpreter_exit(&found.command, &found.args)
                        })
                }
                _ => None,
            };

            if let Some(code) = exit_code {
                shell.update_last_arg_variable(last_arg);
                if let Some(post_execute) = self.post_execute {
                    let _ = post_execute(&mut shell);
                }
                return Ok(ExecutionResult::new(code).into());
            }
        }

        let cmd_context = ExecutionContext {
            shell: &mut shell,
            command_name: self.command_name,
            params: self.params,
        };

        let resolved_path = path.to_string_lossy();
        let result = execute_external_command(
            cmd_context,
            resolved_path.as_ref(),
            self.process_group_id,
            self.argv0.as_deref(),
            &self.args[1..],
        );

        // Update $_ after command execution.
        shell.update_last_arg_variable(last_arg);

        if let Some(post_execute) = self.post_execute {
            let _ = post_execute(&mut shell);
        }

        result
    }
}

/// cash (D3/D4): explain the `/x/...` cliff rather than letting it fail silently.
///
/// D3 accepts Unix drive spellings for paths cash resolves itself — `cd /c/src`,
/// `[ -f /d/data/x ]`, `> /e/out` all work. But D4 forbids rewriting arguments, so a
/// command receives `/c/src/main.tf` verbatim, and any tool without its own MSYS-style
/// translation cannot open it, MS Coreutils among them.
///
/// The tool's own error — "The system cannot find the path specified" — explains
/// nothing, and this is the single easiest mistake to make in cash. So: warn only when
/// the literal spelling does not exist *and* the translated one does. That makes false
/// positives essentially impossible, and says the useful thing.
///
/// Not for a program that reads `/c/x` itself, an MSYS one or cash's own tools, nor under
/// `unixpaths` (D82), where a Windows program is handed `C:/x`.
fn warn_about_unix_drive_spellings(
    context: &ExecutionContext<'_, impl extensions::ShellExtensions>,
    executable_path: &str,
    cmd_args: &[&String],
) {
    use std::io::Write as _;

    if context.shell.options().unix_paths {
        return;
    }

    for arg in cmd_args {
        let Some(translated) = cash_win32::path::unix_drive_spelling(arg) else {
            continue;
        };
        if std::path::Path::new(arg.as_str()).exists() || !translated.exists() {
            continue;
        }
        if reads_unix_paths(Path::new(executable_path)) {
            return;
        }

        let mut stderr = context.stderr();
        let _ = writeln!(
            stderr,
            // The command is deliberately not named. A bundled builtin (D48) re-enters
            // this binary to dispatch, so `command_name` there is cash's own path rather
            // than the `cat` the user typed, which would mislead.
            "cash: {}: a command receives this path as written; cash does not \
             translate Unix path spellings in arguments. Try {} or \
             \"$(winpath {})\"",
            arg,
            cash_win32::path::render(&translated),
            arg,
        );
        break;
    }
}

/// cash (D13): a background job's process leads a group of its own, and the registry is
/// what lets a Ctrl-Break be aimed at it safely later.
fn register_background_leader(child: &sys::process::Child, background: bool) {
    if background && let Some(raw) = child.id() {
        cash_win32::stop::register_group_leader(raw);
    }
}

/// cash (D11/D22): report a process upward so a background job can answer `$!` and
/// `kill %1`. There is a `sink` only when running under a background job; otherwise the
/// caller already holds the child.
///
/// The process is held open first, so its pid stays its own after it ends: Windows hands
/// a pid out again within a second, and a later `kill $!` must find no such process, not
/// whichever one was given the number.
/// Sends a program a background job started the signal `kill` ended the job with, when
/// that happened as the program started (D70).
///
/// The signal did not find it among the job's processes then. The pid was published
/// before this look, so a `kill` after it finds the program there.
fn signal_if_its_job_was_killed(params: &ExecutionParameters, pid: Option<i32>) {
    if let Some(signal) = params
        .job_cancel
        .as_ref()
        .map(|cancel| cancel.load(std::sync::atomic::Ordering::SeqCst))
        .filter(|&signal| signal != 0)
        && let Some(pid) = pid
        && let Ok(signal) = sys::signal::Signal::try_from(signal)
    {
        let _ = sys::signal::kill_job_process(pid, traps::TrapSignal::Signal(signal));
    }
}

fn report_to_job(child: &sys::process::Child, sink: Option<&std::sync::Mutex<Vec<i32>>>) {
    let (Some(raw), Some(sink)) = (child.id(), sink) else {
        return;
    };
    cash_win32::children::hold(raw);
    #[expect(clippy::cast_possible_wrap)]
    if let Ok(mut pids) = sink.lock() {
        pids.push(raw as i32);
    }
}

/// cash (D17): keeps the process substitutions handed to a program as a path from ending
/// before the program has exited.
///
/// The shell learns that a program in the background has ended only when it next looks,
/// so the end is waited for here, on a thread of its own, when there are substitutions
/// to end. The substitutions end as the program does, as in Bash.
fn hold_substitutions_until_exit(
    child: &sys::process::Child,
    ends: &[std::sync::Arc<crate::interp::SubstitutionEnd>],
) {
    if ends.is_empty() {
        return;
    }
    let Some(process) = child.id().and_then(cash_win32::process::Held::open) else {
        return;
    };
    let ends = ends.to_vec();
    let _ = std::thread::Builder::new()
        .name("cash-procsub-end".into())
        .spawn(move || {
            process.wait();
            drop(ends);
        });
}

pub(crate) fn execute_external_command(
    context: ExecutionContext<'_, impl extensions::ShellExtensions>,
    executable_path: &str,
    process_group_id: Option<i32>,
    argv0_override: Option<&str>,
    args: &[CommandArg],
) -> Result<ExecutionSpawnResult, error::Error> {
    // Filter out the args; we only want strings.
    let cmd_args = args
        .iter()
        .filter_map(|e| {
            if let CommandArg::String(s) = e {
                Some(s)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    warn_about_unix_drive_spellings(&context, executable_path, cmd_args.as_slice());

    // Before we lose ownership of the open files, figure out if stdin will be a terminal.
    let child_stdin_is_terminal = context
        .try_fd(openfiles::OpenFiles::STDIN_FD)
        .is_some_and(|f| f.is_terminal());

    // Figure out if we should be setting up a new process group.
    let new_pg = matches!(
        context.params.process_group_policy,
        ProcessGroupPolicy::NewProcessGroup
    );

    // Compose the std::process::Command that encapsulates what we want to launch.
    // argv[0] defaults to context.command_name (the user-facing name of the
    // command) unless the caller specified an explicit override.
    let argv0 = argv0_override.unwrap_or(context.command_name.as_str());
    #[allow(unused_mut, reason = "only mutated on unix platforms")]
    let mut cmd = compose_std_command(
        &context,
        executable_path,
        argv0,
        cmd_args.as_slice(),
        false, /* empty environment? */
    )?;

    // Set up process group state.
    if new_pg {
        // Check if we'll be doing terminal control setup (which includes setsid)
        if child_stdin_is_terminal && context.shell.options().external_cmd_leads_session {
            // Don't set process_group(0) - setsid() in pre_exec will handle it
            cmd.lead_session();
        } else {
            // Normal case: create new process group in current session
            cmd.process_group(0);
            if child_stdin_is_terminal {
                cmd.take_foreground();
            }
        }
    } else {
        // We need to join an established process group.
        if let Some(pgid) = process_group_id {
            cmd.process_group(pgid);
        }
    }

    // When tracing is enabled, report.
    tracing::debug!(
        target: trace_categories::COMMANDS,
        "Spawning: cmd='{} {}'",
        cmd.get_program().to_string_lossy().to_string(),
        cmd.get_args()
            .map(|a| a.to_string_lossy().to_string())
            .join(" ")
    );

    let kill_on_drop = context.shell.options().kill_external_commands_on_drop;
    match sys::process::spawn(cmd, kill_on_drop, &context.params) {
        Ok(child) => {
            register_background_leader(&child, context.params.background);

            // Retrieve the pid.
            #[expect(clippy::cast_possible_wrap)]
            let pid = child.id().map(|id| id as i32);
            let mut actual_pgid = process_group_id;
            if let Some(pid) = &pid {
                if new_pg {
                    actual_pgid = Some(*pid);
                }
            } else {
                tracing::warn!("could not retrieve pid for child process");
            }

            report_to_job(&child, context.params.spawned_pid_sink.as_deref());
            hold_substitutions_until_exit(&child, &context.params.substitution_ends);

            // The pid is now readable, so `&` may return and `$!` will answer.
            if let Some(ready) = &context.params.spawned_pid_ready {
                ready.notify_one();
            }

            signal_if_its_job_was_killed(&context.params, pid);

            Ok(ExecutionSpawnResult::StartedProcess(
                processes::ChildProcess::new(child, pid, actual_pgid),
            ))
        }
        Err(spawn_err) => {
            if context.shell.options().interactive {
                sys::terminal::move_self_to_foreground()?;
            }

            if spawn_err.kind() == std::io::ErrorKind::NotFound {
                if !context.shell.working_dir().exists() {
                    Err(
                        error::ErrorKind::WorkingDirMissing(context.shell.working_dir().to_owned())
                            .into(),
                    )
                } else {
                    Err(error::ErrorKind::CommandNotFound(context.command_name).into())
                }
            } else {
                // Windows refuses to start a directory as access denied; Bash says what it is.
                let spawn_err = if Path::new(executable_path).is_dir() {
                    std::io::Error::from(std::io::ErrorKind::IsADirectory)
                } else {
                    spawn_err
                };
                Err(
                    error::ErrorKind::FailedToExecuteCommand(context.command_name, spawn_err)
                        .into(),
                )
            }
        }
    }
}

/// Runs `builtin`; `special` when it was not run through `command` (or by a builtin that
/// starts commands), which takes away a special builtin's power to end the shell.
async fn execute_builtin_command<SE: extensions::ShellExtensions>(
    builtin: &builtins::Registration<SE>,
    mut context: ExecutionContext<'_, SE>,
    args: Vec<CommandArg>,
    special: bool,
) -> Result<ExecutionResult, error::Error> {
    // In POSIX mode, special builtins that return errors are to be treated as fatal, and
    // so are the errors they say and note, as in Bash; through `command` neither is.
    let mark_errors_fatal =
        special && builtin.special_builtin && context.shell.options().posix_mode;
    let interactive = context.shell.options().interactive;
    context.shell.take_special_builtin_error();
    context.shell.note_unspecial_call(!special);

    // `eval`, `source` and `.` hold their redirections in the shell while they run, as a
    // function call does and as Bash applies them: an `exec` in what they run changes what
    // the commands after it there see (`eval 'exec >log; echo a' >out` writes `a` to
    // `log`), and is undone with them. They were the builtin's alone, and the `exec` the
    // shell's for good.
    let holds_redirections = matches!(context.command_name.as_str(), "eval" | "source" | ".");

    // The builtin's output is gathered into larger writes, unless it streams, or is run
    // by `stdbuf -oL` (`crate::output`); what `eval` and the like run gathers its own.
    let output =
        if builtin.streams_output || context.params.builtins_stream_output || holds_redirections {
            context.params.stream_output();
            None
        } else {
            context.params.gather_output(context.shell)
        };

    // Release a background job's `$!` waiter once this builtin is done. A builtin is the
    // shell's own code, so if it did not publish a pid along the way there will never be
    // one — and waiting for it to finish is what keeps `while true; do :; done &` from
    // hanging the shell.
    //
    // *After* the call, not before: a bundled utility (D48) is dispatched as a builtin
    // that re-enters the binary as a child process, so its pid appears partway through.
    // Releasing on entry would make `sleep 10 & echo $!` empty again.
    let pid_ready = context.params.spawned_pid_ready.clone();
    // One that starts no command will publish no pid at all, and `&` need not wait for it
    // to end: `grep -r … &` held the shell for the whole search.
    if !builtin.may_start_commands {
        if let Some(ready) = &pid_ready {
            ready.notify_one();
        }
    }
    let ExecutionContext {
        shell,
        command_name,
        mut params,
    } = context;
    let held = holds_redirections.then(|| interp::hold_redirections(shell, &mut params));
    let context = ExecutionContext {
        shell: &mut *shell,
        command_name,
        params,
    };
    let mut outcome = (builtin.execute_func)(context, args).await;
    if let Some(held) = held {
        interp::release_redirections(shell, held);
    }
    if let Some(ready) = pid_ready {
        ready.notify_one();
    }

    // What is left of the output is written now; a write that failed fails the builtin,
    // as the write itself would have without the buffer.
    if let Some((output, made_here)) = output {
        if let Err(write_error) = output.finish(made_here) {
            if outcome.is_ok() {
                outcome = Err(write_error.into());
            }
        }
    }

    let noted = shell.take_special_builtin_error();
    match outcome {
        Ok(mut result) => {
            if mark_errors_fatal && noted && !interactive {
                result.next_control_flow = ExecutionControlFlow::ExitShell;
            }
            Ok(result)
        }
        Err(e) => {
            // A builtin whose reader went away ends the shell it runs in, a pipeline stage,
            // a subshell or a script, with 141 and in silence, as SIGPIPE ends Bash's
            // (D71). It only failed, so `while :; do echo y; done | head -1` went on for
            // ever.
            if let Some(io_err) = e.as_io_error() {
                // A read or a write the stop token failed, passed up with `?`: the builtin
                // ended as a program Ctrl-C or `kill` ends, in silence. The shell acts on
                // the Ctrl-C before the next command, the INT trap and all, and a killed
                // job's status is the signal's.
                if is_stopped(io_err) {
                    return Ok(ExecutionResult::new(130));
                }
                if io_err.kind() == std::io::ErrorKind::BrokenPipe {
                    let mut result = ExecutionResult::from(ExecutionExitCode::from(io_err));
                    if !interactive {
                        result.next_control_flow = ExecutionControlFlow::ExitShell;
                    }
                    return Ok(result);
                }
            }

            Err(if mark_errors_fatal { e.into_fatal() } else { e })
        }
    }
}

pub(crate) async fn invoke_shell_function(
    function: functions::Registration,
    mut context: ExecutionContext<'_, impl extensions::ShellExtensions>,
    args: &[CommandArg],
) -> Result<ExecutionSpawnResult, error::Error> {
    let ast::FunctionBody(body, redirects) = &function.definition().body;

    // Apply any redirects specified at function definition-time.
    if let Some(redirects) = redirects {
        for redirect in &redirects.0 {
            interp::setup_redirect(context.shell, &mut context.params, redirect).await?;
        }
    }

    let positional_args = args.iter().map(|a| a.to_string());

    // Note that we're going deeper. Once we do this, we need to make sure we don't bail early
    // before "exiting" the function.
    context.shell.enter_function(
        context.command_name.as_str(),
        &function,
        positional_args,
        &context.params,
    )?;
    // Inside no loop, as in Bash: `break` in a function called from a loop says so, and
    // the function goes on. The caller's loops are its own again after.
    let caller_loops = context.shell.loop_depth();
    context.shell.set_loop_depth(0);
    // The call's redirections, and the definition's, are the shell's while it runs, as in
    // Bash: an `exec` in the function changes what its commands after it see.
    let held = interp::hold_redirections(context.shell, &mut context.params);

    // A function executes within the current shell process and shares its caller's open files,
    // so the parameters are passed through by shared reference rather than cloned. This prevents
    // direct mutation of the caller's `ExecutionParameters` open-file table, though the function
    // may still change the shell's persistent open files via builtins (e.g. `exec`).
    //
    // The DEBUG trap runs first, where the function inherits it (`set -T`, or `declare -t`),
    // on the line of its body's `{`, `$BASH_COMMAND` still the call, as Bash runs it at a
    // function's start; a trap that returns skips the body, and under `extdebug` one that
    // fails skips it with the trap's status.
    let result = match interp::run_debug_trap(context.shell, &context.params, || None, body).await {
        Ok(interp::DebugTrap::Skip(result) | interp::DebugTrap::Leave(result)) => Ok(result),
        // Boxed: a function's body may call it again (D86).
        Ok(interp::DebugTrap::Run) => interp::execute_boxed(body, context.shell, &context.params)
            .await
            .map_err(|e| e.located_at(context.shell.error_prefix())),
        Err(error) => Err(error),
    };

    // The RETURN trap runs in the function's own context, before its frame is popped, and
    // sees the caller-visible `$?`. A body that ran to its end leaves `LINENO` at its `{`,
    // as Bash's does; a `return` leaves it at the `return`.
    if let Ok(done) = &result {
        if !matches!(
            done.next_control_flow,
            ExecutionControlFlow::ReturnFromFunctionOrScript
        ) {
            context.shell.set_current_cmd(body);
        }
        run_return_trap(context.shell, &context.params).await;
    } else {
        context.shell.take_status_before_return();
    }

    // We've come back out, reflect it.
    interp::release_redirections(context.shell, held);
    context.shell.set_loop_depth(caller_loops);
    context.shell.leave_function()?;

    // Get the actual execution result from the body of the function.
    let mut result = result?;

    // Handle control-flow. A function is inside no loop, so no `break` or `continue` leaves
    // it: one that did is spent here. It was "not yet implemented", status 99.
    match result.next_control_flow {
        ExecutionControlFlow::BreakLoop { .. }
        | ExecutionControlFlow::ContinueLoop { .. }
        | ExecutionControlFlow::ReturnFromFunctionOrScript => {
            result.next_control_flow = ExecutionControlFlow::Normal;
        }
        _ => {}
    }

    Ok(result.into())
}

/// Fires the `RETURN` trap at the end of a function or sourced script, if one is set and
/// visible in the current scope. As in Bash, the handler sees the `$?` from before
/// any `return` that ended the body, not the returned status.
pub(crate) async fn run_return_trap(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) {
    let before_return = shell.take_status_before_return();
    if !shell.traps().handles(traps::TrapSignal::Return) {
        return;
    }
    if let Some(status) = before_return {
        shell.set_last_exit_status(status);
    }
    let _ = shell
        .invoke_trap_handler(traps::TrapSignal::Return, params)
        .await;
}

/// What a pipeline stage that ran in a shell of its own leaves to the pipeline: its
/// status, as all a forked stage leaves Bash is its exit status. An error ends the stage,
/// shown on its standard error, and an `exit`, `break` or `return` ends only the stage:
/// either ended the whole shell (`read -u 99 x | cat`, `true | exit 4`;
/// `REVIEW_REPORT.md` EXE-02). An interrupt is passed on, for the shell to act on.
pub(crate) fn stage_result<SE: extensions::ShellExtensions>(
    shell: &Shell<SE>,
    params: &ExecutionParameters,
    outcome: Result<ExecutionResult, error::Error>,
) -> Result<ExecutionResult, error::Error> {
    match outcome {
        Ok(result) => Ok(ExecutionResult::from(result.exit_code)),
        Err(error) if error.is_silent_interrupt() => Err(error),
        Err(error) => {
            let _ = shell.display_error(&mut params.stderr(shell), &error);
            Ok(ExecutionResult::from(error.into_result(shell).exit_code))
        }
    }
}

pub(crate) async fn invoke_command_in_subshell_and_get_output(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    s: String,
) -> Result<String, error::Error> {
    // Instantiate a subshell to run the command in.
    let mut subshell = shell.substitution_shell();
    subshell.enter_substitution();

    // Command substitutions don't inherit errexit by default. Only inherit it when
    // command_subst_inherits_errexit is enabled, or in POSIX mode, as in Bash, otherwise
    // disable errexit in the subshell.
    if !shell.options().command_subst_inherits_errexit && !shell.options().posix_mode {
        subshell.options_mut().exit_on_nonzero_command_exit = false;
    }

    // Get our own set of parameters we can customize and use.
    let mut params = params.clone();
    params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;

    // Set up pipe so we can read the output.
    let (reader, writer) = std::io::pipe()?;
    params.set_fd(OpenFiles::STDOUT_FD, writer.into());

    let mut async_reader = sys::async_pipe::AsyncPipeReader::new(reader)?;

    let cmd_join_handle = tokio::spawn(run_substitution_command(subshell, params, s));

    let output_str = async_reader.read_to_string().await?;

    // Now observe the command's completion.
    let run_result = cmd_join_handle.await?;
    let cmd_result = run_result?;

    // Store the status.
    shell.set_last_exit_status(cmd_result.exit_code.into());

    // Note: $_ is naturally isolated from the parent because we cloned the
    // shell to run the substitution.

    Ok(output_str)
}

async fn run_substitution_command(
    mut shell: Shell<impl extensions::ShellExtensions>,
    mut params: ExecutionParameters,
    command: String,
) -> Result<ExecutionResult, error::Error> {
    // Parse the string into a whole shell program.
    let parse_result = shell.parse_string(command);

    // Check for a command that is only an input redirection ("< file").
    // If detected, emulate `cat file` to stdout and return immediately.
    // If we failed to parse, then we'll fall below and handle it there.
    if let Ok(program) = &parse_result {
        if let Some(redir) = try_unwrap_bare_input_redir_program(program) {
            interp::setup_redirect(&mut shell, &mut params, redir).await?;
            std::io::copy(&mut params.stdin(&shell), &mut params.stdout(&shell))?;
            return Ok(ExecutionResult::new(0));
        }
    }

    // TODO(source-info): review this
    let source_info = crate::SourceInfo::from("main");

    // Its lines are the line it is on, as in Bash; the shell is a copy, so nothing needs
    // taking back.
    let _nested = shell.enter_nested_text();

    // Handle the parse result using default shell behavior. `break 1 2` and its kin end
    // the substitution, status 1, as Bash's child process ends; it abandoned the command
    // the substitution was in.
    let result = match shell
        .run_parsed_result(parse_result, &source_info, &params)
        .await
    {
        Err(error) if error.unwinds_strings() => {
            let _ = shell.display_error(&mut params.stderr(&shell), &error);
            ExecutionResult::general_error()
        }
        result => result?,
    };
    // Its own EXIT trap runs as it ends, into the output taken, as in Bash.
    let status = shell.end_subshell(result.exit_code.into(), &params).await;
    Ok(ExecutionResult {
        exit_code: status.into(),
        ..result
    })
}

// Detects a subshell command that consists solely of a single input redirection
// (e.g., "< file"), returning the IoRedirect when present.
fn try_unwrap_bare_input_redir_program(program: &ast::Program) -> Option<&ast::IoRedirect> {
    // We're looking for exactly one complete command...
    let [complete] = program.complete_commands.as_slice() else {
        return None;
    };

    // ...a single list item...
    let ast::CompoundList(items) = complete;
    let [item] = items.as_slice() else {
        return None;
    };

    // ...with a single pipeline (no && or || chaining)...
    let and_or = &item.0;
    if !and_or.additional.is_empty() {
        return None;
    }

    // ...not negated...
    let pipeline = &and_or.first;
    if pipeline.bang {
        return None;
    }

    // ...with a single command in the pipeline...
    let [ast::Command::Simple(simple_cmd)] = pipeline.seq.as_slice() else {
        return None;
    };

    // ...with no program word/name and no suffix...
    if simple_cmd.word_or_name.is_some() || simple_cmd.suffix.is_some() {
        return None;
    }

    // ...and exactly one prefix containing an I/O redirect...
    let prefix = simple_cmd.prefix.as_ref()?;
    let [ast::CommandPrefixOrSuffixItem::IoRedirect(redir)] = prefix.0.as_slice() else {
        return None;
    };

    // ...that is a file input redirection to a filename, targeting stdin.
    match redir {
        ast::IoRedirect::File(
            fd,
            ast::IoFileRedirectKind::Read,
            ast::IoFileRedirectTarget::Filename(..),
        ) if fd.is_none_or(|fd| fd == openfiles::OpenFiles::STDIN_FD) => Some(redir),
        _ => None,
    }
}
