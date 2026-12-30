//! `cash doctor` — **D35**.
//!
//! cash requires no particular userland and resolves whatever is on `PATH` (D8). The
//! trouble is that a broken userland on Windows does not announce itself. A real machine
//! surveyed while writing the spec had:
//!
//! - every Unix command shimmed to **BusyBox**, so `awk` was a POSIX subset with none of
//!   gawk's extensions
//! - GnuWin32 `coreutils` and GNU `grep` installed but **unreachable**, their shims
//!   silently overwritten by a later BusyBox install
//! - `find` and `sort` shadowed by DOS `C:\WINDOWS\system32\find.exe` and `sort.exe`,
//!   which came earlier on `PATH` — so `find . -name '*.tf'` quietly hit the DOS tool
//!
//! None of that produces an error message. It produces wrong answers.
//!
//! The report fits the window, up to 100 columns: a line for each check that passed, then
//! each warning and note with what to do about it, one way to fix it to a line, what to
//! type in a column. A path in what was found is written as cash prints it, the home
//! directory as `~`; a path in a fix is written out in full, to be pasted. On a terminal,
//! and unless `NO_COLOR` is set, `ok` is green, `note` cyan, `WARN` yellow, and what to
//! type bold.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use cash_win32::env::{Environment, split_path};
use cash_win32::resolve::{DEFAULT_PATHEXT, parse_pathext, resolve};
use unicode_width::UnicodeWidthStr;

/// The report is laid out for this many columns, and narrower when the window is.
const WIDTH: usize = 100;

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Ok,
    Note,
    Warn,
}

impl Level {
    /// The marker in front of a finding, its colour marked for [`paint`].
    fn marker(self) -> String {
        let (colour, word) = match self {
            Self::Ok => (GREEN, "ok  "),
            Self::Note => (CYAN, "note"),
            Self::Warn => (YELLOW, "WARN"),
        };
        format!("{colour}{word}{PLAIN}")
    }
}

/// Marks in the report's text, of no width, that [`paint`] turns into colours on a
/// terminal or drops: what to type ([`typed`]) between `BOLD` and `UNBOLD`, a marker
/// between its colour and `PLAIN`.
const BOLD: char = '\u{1}';
const UNBOLD: char = '\u{2}';
const GREEN: char = '\u{3}';
const CYAN: char = '\u{4}';
const YELLOW: char = '\u{5}';
const PLAIN: char = '\u{6}';

/// Whether `c` is one of the marks [`paint`] reads.
fn is_mark(c: char) -> bool {
    ('\u{1}'..='\u{6}').contains(&c)
}

/// The columns `text` takes on the screen, its marks taking none.
fn columns(text: &str) -> usize {
    text.chars()
        .filter(|&c| !is_mark(c))
        .collect::<String>()
        .width()
}

/// `text`, something to type, marked to be bold and kept as one word.
fn typed(text: &str) -> String {
    format!("{BOLD}{}{UNBOLD}", unbroken(text))
}

/// The report's marks as ANSI colours, or dropped when `colour` is off.
fn paint(report: &str, colour: bool) -> String {
    report
        .chars()
        .map(|c| match (c, colour) {
            (BOLD, true) => "\x1b[1m".to_owned(),
            (UNBOLD, true) => "\x1b[22m".to_owned(),
            (GREEN, true) => "\x1b[32m".to_owned(),
            (CYAN, true) => "\x1b[36m".to_owned(),
            (YELLOW, true) => "\x1b[1;33m".to_owned(),
            (PLAIN, true) => "\x1b[0m".to_owned(),
            (c, _) if is_mark(c) => String::new(),
            (c, _) => c.to_string(),
        })
        .collect()
}

struct Finding {
    level: Level,
    /// What was found: one short line for an `ok`, a sentence for a note or a warning.
    text: String,
    /// Names under the text, each with what it means for that one.
    rows: Vec<(String, String)>,
    /// What to do about it.
    fix: Option<String>,
}

impl Finding {
    fn ok(text: impl Into<String>) -> Self {
        Self::new(Level::Ok, text, None)
    }

    fn note(text: impl Into<String>, fix: Option<String>) -> Self {
        Self::new(Level::Note, text, fix)
    }

    fn warn(text: impl Into<String>, fix: Option<String>) -> Self {
        Self::new(Level::Warn, text, fix)
    }

    fn new(level: Level, text: impl Into<String>, fix: Option<String>) -> Self {
        Self {
            level,
            text: text.into(),
            rows: Vec::new(),
            fix,
        }
    }
}

/// Commands a bash script is entitled to assume exist.
///
/// Only the ones cash does **not** carry are listed. A builtin needs no diagnosis: it is
/// present by construction, and an earlier version of this list asked about `cat`, `cut`,
/// `tr`, `sort`, `head`, `tail`, `wc` and `mktemp` — all builtins — then told the user to
/// `winget install` something they already had. Checking cash's own resolution rather
/// than `PATH` is what stops that class of advice.
const EXPECTED: &[(&str, &str)] = &[];

/// Commands cash answers for itself, checked to confirm it still does.
///
/// A regression here means a builtin was dropped or shadowed, which is worth knowing —
/// but it is the opposite question from EXPECTED, and gets the opposite advice.
const CARRIED: &[&str] = &[
    "ps", "top", "find", "xargs", "less", "more", "which", "kill", "cat", "mktemp", "hostname",
    "chmod", "chown", "chgrp", "logger", "id", "groups", "awk", "sed", "stat", "tty", "nohup",
    "who", "users", "pinky", "logname", "hostid", "pathchk", "install", "dos2unix", "unix2dos",
    "fuser", "lsof", "ss", "ping", "stty", "tput", "iconv", "column", "xxd", "hexdump", "uuidgen",
    "xdg-open", "pbcopy", "pbpaste", "flock", "watch", "free", "nice", "renice", "nc", "diff",
    "cmp", "grep", "suspend", "mkfifo", "stdbuf", "getconf", "locale", "gzip", "gunzip", "zcat",
    "bzip2", "bunzip2", "bzcat", "xz", "unxz", "xzcat", "lzma", "unlzma", "lzcat", "zstd",
    "unzstd", "zstdcat", "tar", "zip", "unzip", "zipinfo", "7z", "7za", "rar", "unrar",
];

/// Run the diagnostic. Returns a process exit code.
pub fn run() -> u8 {
    let env = Environment::from_process();
    let path_value = env.get("PATH").unwrap_or_default();
    let entries: Vec<PathBuf> = split_path(path_value).map(PathBuf::from).collect();
    let pathext = env.get("PATHEXT").map_or_else(
        || DEFAULT_PATHEXT.iter().map(|s| (*s).to_string()).collect(),
        parse_pathext,
    );
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    let mut findings = Vec::new();

    let builtins = builtin_names();

    // In the order the report gives them: what passed first, then the notes. Scoop and
    // git first: what the rest of the advice installs with, and what most work needs.
    check_scoop(&mut findings, &entries, &pathext, &cwd);
    check_git(&mut findings, &entries, &pathext, &cwd);
    check_shells(&mut findings, &entries, &pathext, &cwd);
    check_own_path(&mut findings);
    check_userland(&mut findings, &builtins, &entries);
    check_commands(&mut findings, &builtins, &entries, &pathext, &cwd);
    check_busybox(&mut findings, &builtins, &entries, &pathext, &cwd);
    check_dos_shadowing(&mut findings, &builtins, &entries, &pathext, &cwd);
    check_deliberate_shadows(&mut findings, &builtins, &entries, &pathext, &cwd);
    check_program_shadows(&mut findings, &builtins, &entries, &pathext, &cwd);
    check_platform(&mut findings);
    check_carapace(&mut findings, &entries, &pathext, &cwd);
    check_sudo(&mut findings);
    check_session(&mut findings);
    let header = install_header(&mut findings);

    // Coloured as cash's errors are: on a terminal, and only while `NO_COLOR` is unset.
    let colour = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    print!("{}", paint(&render(&header, &findings, width()), colour));
    u8::from(findings.iter().any(|finding| finding.level == Level::Warn))
}

/// The columns the report has: the window's, up to [`WIDTH`]; [`WIDTH`] when the output
/// is not a console.
fn width() -> usize {
    if !std::io::stdout().is_terminal() {
        return WIDTH;
    }
    cash_win32::termios::window_size()
        .map_or(WIDTH, |(_, columns)| usize::from(columns).clamp(40, WIDTH))
}

/// The report for `findings` under `header`, in lines that end before the last of
/// `width` columns: a line for each check that passed, then each warning and each note,
/// a blank line apart, and the verdict.
fn render(header: &str, findings: &[Finding], width: usize) -> String {
    let limit = width.saturating_sub(1);
    let mut lines = wrap("", "  ", &format!("cash doctor · {header}"), limit);
    lines.push(String::new());
    for finding in findings.iter().filter(|f| f.level == Level::Ok) {
        lines.extend(block(finding, limit));
    }
    let blank = |lines: &mut Vec<String>| {
        if lines.last().is_some_and(|line| !line.is_empty()) {
            lines.push(String::new());
        }
    };
    for level in [Level::Warn, Level::Note] {
        for finding in findings.iter().filter(|f| f.level == level) {
            blank(&mut lines);
            lines.extend(block(finding, limit));
        }
    }
    blank(&mut lines);
    let warnings = findings.iter().filter(|f| f.level == Level::Warn).count();
    if warnings == 0 {
        lines.push("No problems found.".to_owned());
    } else {
        let verdict = format!(
            "{warnings} warning{}: cash works regardless, but scripts may get quietly wrong \
             answers from the tools above.",
            if warnings == 1 { "" } else { "s" }
        );
        lines.extend(wrap("", "", &verdict, limit));
    }
    let mut out = lines.join("\n").replace(NO_BREAK, " ");
    out.push('\n');
    out
}

/// What stands for a space inside a path or a command until the report is printed, so
/// that it is one word to [`wrap`]: `C:/Program Files/Git` is never cut after `Program`,
/// nor `sudo -u USER` after `sudo`.
const NO_BREAK: char = '\u{a0}';

/// `text` with its spaces made [`NO_BREAK`]s.
fn unbroken(text: &str) -> String {
    text.replace(' ', &NO_BREAK.to_string())
}

/// `path` written out in full, for a fix to be pasted from.
fn pasted(path: &Path) -> String {
    unbroken(&cash_win32::path::render(path))
}

/// One finding in lines of at most `limit` columns: the marker and the text, the rows
/// under it with their names in a column, and each way to fix it after an arrow.
///
/// A fix is one way per line (`\n` between them); a way written `LABEL\tTYPED` puts what
/// to type in a column after the labels of its fix, so that two ways line up.
fn block(finding: &Finding, limit: usize) -> Vec<String> {
    const TEXT: &str = "        ";
    const UNDER: &str = "          ";
    let marker = format!("  {}  ", finding.level.marker());
    let mut lines = wrap(&marker, TEXT, &finding.text, limit);
    let names = finding
        .rows
        .iter()
        .map(|(name, _)| columns(name))
        .max()
        .unwrap_or(0);
    for (name, meaning) in &finding.rows {
        let first = format!("{UNDER}{name}{}  ", " ".repeat(names - columns(name)));
        let rest = " ".repeat(UNDER.len() + names + 2);
        lines.extend(wrap(&first, &rest, meaning, limit));
    }
    if let Some(fix) = &finding.fix {
        let ways: Vec<(&str, Option<&str>)> = fix
            .split('\n')
            .map(|way| match way.split_once('\t') {
                Some((label, typed)) => (label, Some(typed)),
                None => (way, None),
            })
            .collect();
        let labels = ways
            .iter()
            .filter(|(_, typed)| typed.is_some())
            .map(|(label, _)| columns(label))
            .max()
            .unwrap_or(0);
        let column = TEXT.len() + 2 + labels + 2;
        for (label, typed) in ways {
            match typed {
                // In the column when it fits the line, else under the label.
                Some(typed) if column + columns(typed) <= limit => {
                    let pad = " ".repeat(labels - columns(label));
                    let first = format!("{TEXT}→ {label}{pad}  ");
                    lines.extend(wrap(&first, &" ".repeat(column), typed, limit));
                }
                Some(typed) => {
                    lines.extend(wrap(&format!("{TEXT}→ "), UNDER, label, limit));
                    lines.extend(wrap(UNDER, UNDER, typed, limit));
                }
                None => lines.extend(wrap(&format!("{TEXT}→ "), UNDER, label, limit)),
            }
        }
    }
    lines
}

/// `text`'s words, split at spaces, in lines of at most `limit` columns, the first after
/// `first` and the others after `rest`. A word longer than a line has a line of its own.
fn wrap(first: &str, rest: &str, text: &str, limit: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = first.to_owned();
    let mut empty = true;
    for word in text.split(' ').filter(|word| !word.is_empty()) {
        if !empty && columns(&line) + 1 + columns(word) > limit {
            lines.push(std::mem::replace(&mut line, rest.to_owned()));
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    lines.push(line);
    lines
}

/// `items` as prose: `a`, `a and b`, `a, b and c`.
fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `path` as cash prints it, with the home directory (`$HOME`, else `%USERPROFILE%`) as `~`,
/// and its spaces [`unbroken`], for a finding's text.
pub(crate) fn shown(path: &Path) -> String {
    unbroken(&shown_from(path, crate::init_rc::home().as_deref()))
}

/// `path` as cash prints it, `home` and what is under it written from `~`.
fn shown_from(path: &Path, home: Option<&Path>) -> String {
    let text = cash_win32::path::render(path);
    let Some(home) = home.map(cash_win32::path::render) else {
        return text;
    };
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return text;
    }
    let (Some(head), Some(tail)) = (text.get(..home.len()), text.get(home.len()..)) else {
        return text;
    };
    if head.eq_ignore_ascii_case(home) && (tail.is_empty() || tail.starts_with('/')) {
        format!("~{tail}")
    } else {
        text
    }
}

/// The report's first line: this cash's version and where it is. An installed cash is
/// in `current`, the junction beside its version directory; a window open since before an
/// upgrade runs the version it started with, which a note says, with the one `current`
/// names now.
fn install_header(findings: &mut Vec<Finding>) -> String {
    let version = format!("cash {}", env!("CARGO_PKG_VERSION"));
    let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return version;
    };
    let directory = exe.parent().map_or_default(shown);
    let Some(layout) = cash_win32::install_layout::layout(&exe, cash_win32::junction::is_junction)
    else {
        return format!("{version} in {directory}");
    };
    let current = shown(&layout.current);
    if cash_win32::junction::points_at(&layout.current, &layout.version_dir) {
        return format!("{version} in {current}");
    }
    let named = cash_win32::junction::target(&layout.current)
        .and_then(|target| Some(target.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let own = layout
        .version_dir
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    findings.push(if named.is_empty() {
        Finding::note(
            format!("this window's cash is {own}, and {current} names another"),
            Some("windows opened from now on start the one current names".into()),
        )
    } else {
        Finding::note(
            format!("this window's cash is {own}, and {current} is {named}"),
            Some(format!("windows opened from now on start {named}")),
        )
    });
    format!("{version} in {directory}")
}

fn check_session(findings: &mut Vec<Finding>) {
    // As the session found it before making cash's own job, which every process is in
    // once it exists.
    let nested =
        cash_win32::session::started_nested().unwrap_or_else(cash_win32::spawn::in_any_job);
    findings.push(Finding::ok(if nested {
        "runs inside another job object, which works since Windows 8"
    } else {
        "not inside another job object"
    }));
}

fn check_platform(findings: &mut Vec<Finding>) {
    findings.push(Finding::note(
        format!(
            "{} says Windows_NT, $OSTYPE says windows",
            typed("uname -s")
        ),
        Some("a script that tests only MINGW*|MSYS* needs Windows_NT* too".into()),
    ));
}

/// Every name cash answers for itself, without building a shell.
pub(crate) fn builtin_names() -> std::collections::HashSet<String> {
    let mut names = cash_shell::entry::default_builtin_names(cash_builtins::BuiltinSet::BashMode);

    // The bundled utilities (D48) register as builtins too, but only once their registry
    // is installed. Installing is idempotent, so doing it here makes the diagnostic
    // independent of whether `main` reached that step before dispatching.
    cash_shell::bundled::install_default_providers();
    if let Some(bundled) = cash_shell::bundled::registry() {
        names.extend(bundled.keys().cloned());
    }

    names
}

/// The commands cash answers itself, confirmed to still be its own, and the directories of
/// `cash --link-tools` links on PATH (D65) with whether each link is still this
/// `cash.exe`. An upgrade replaces `cash.exe` with a new file, and the links keep the old
/// one: they go on running the old cash until `cash --link-tools` refreshes them.
fn check_userland(
    findings: &mut Vec<Finding>,
    builtins: &std::collections::HashSet<String>,
    entries: &[PathBuf],
) {
    let missing: Vec<&str> = CARRIED
        .iter()
        .copied()
        .filter(|name| !builtins.contains(*name))
        .collect();
    if !missing.is_empty() {
        findings.push(Finding::warn(
            format!("built-in commands are missing: {}", missing.join(", ")),
            Some("this is a build problem, not a machine problem".into()),
        ));
    }

    let mut current = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let Ok(dir) = std::fs::canonicalize(entry) else {
            continue;
        };
        if !seen.insert(dir.clone()) {
            continue;
        }
        let Some((total, stale)) = crate::link_tools::stale_links(&dir) else {
            continue;
        };
        if stale.is_empty() {
            current.push(format!("{total} tool links in {}", shown(&dir)));
            continue;
        }
        let mut names = stale.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        if stale.len() > 8 {
            names.push_str(", ...");
        }
        findings.push(Finding::warn(
            format!(
                "{} of {total} tool links in {} are not this cash.exe (an older one, or \
                 replaced): {names}",
                stale.len(),
                shown(&dir)
            ),
            Some(typed(&format!(
                "cash --link-tools '{}'",
                cash_win32::path::render(&dir)
            ))),
        ));
    }

    let mut parts = Vec::new();
    if missing.is_empty() {
        parts.push(format!(
            "{} commands built in ({} lists them)",
            builtins.len(),
            typed("help")
        ));
    }
    parts.extend(current);
    if !parts.is_empty() {
        findings.push(Finding::ok(parts.join("; ")));
    }
}

/// What a program started from cash (node, make) gets when it looks on PATH for `sh` or
/// `bash`. Command resolution makes both this cash in a cash script, whatever PATH
/// holds (D7), but such a program searches PATH itself, where a bare Windows has the WSL
/// launcher for `bash`, which goes on under Linux, and nothing for `sh`. cash puts its shells
/// directory ([`crate::agent_bash`]) first on PATH as it starts, for them. A program that
/// leaves the search to `CreateProcess` (Python's `subprocess`) is beyond that: Windows
/// looks in System32 before PATH, so its `bash` is WSL's from Git Bash too.
fn check_shells(findings: &mut Vec<Finding>, entries: &[PathBuf], pathext: &[String], cwd: &Path) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let directory = crate::agent_bash::stable_directory(&exe);
    // A window open since before an upgrade runs the old cash, and `current` has the new.
    let current = directory.with_file_name("cash.exe");
    let is_cash = |path: &Path| {
        cash_win32::fs::same_file(path, &exe) || cash_win32::fs::same_file(path, &current)
    };

    // Run from PowerShell or cmd, whose PATH a cash window does not have as it is: with the
    // directory first, as that window's cash puts it.
    let from_cash = cash_win32::facts::parent_pid()
        .and_then(cash_win32::process::image_path)
        .is_some_and(|parent| is_cash(&parent));
    let mut searched = entries.to_vec();
    if !from_cash && let Some(first) = cash_win32::install_layout::shells_directory(&exe) {
        searched.insert(0, first);
    }

    let others: Vec<(&str, Option<PathBuf>)> = ["bash", "sh"]
        .into_iter()
        .map(|shell| {
            let found = resolve(shell, &searched, pathext, cwd);
            (shell, found.map(|found| found.target().to_path_buf()))
        })
        .filter(|(_, found)| !found.as_deref().is_some_and(is_cash))
        .collect();
    let made = cash_win32::install_layout::SHELL_NAMES
        .iter()
        .all(|name| is_cash(&directory.join(name)));
    let place = made.then(|| {
        let listed = searched
            .iter()
            .any(|entry| cash_win32::fs::same_file(entry, &directory));
        (directory.as_path(), listed)
    });
    findings.push(shells_finding(&others, place));
}

/// The line about `sh` and `bash` on PATH: `others` are those of them that are not this
/// cash, each with the file found, and `place` the directory that holds cash by both names,
/// when it does, with whether it is on PATH.
fn shells_finding(others: &[(&str, Option<PathBuf>)], place: Option<(&Path, bool)>) -> Finding {
    if others.is_empty() {
        return Finding::ok(
            "sh and bash on PATH are this cash, for programs started from cash too",
        );
    }
    let gets: Vec<String> = others
        .iter()
        .map(|(shell, found)| {
            let what = match found {
                None => "nothing".to_owned(),
                Some(path) if *shell == "bash" && is_system32(path) => "WSL's bash.exe".to_owned(),
                Some(path) => shown(path),
            };
            format!("{what} for {}", typed(shell))
        })
        .collect();
    let mut text = format!("a program started from cash gets {}", join_and(&gets));
    let fix = match place {
        None => format!(
            "make cash's own, first on PATH from its next start:\t{}",
            typed("cash --agent-bash")
        ),
        Some((directory, listed)) => {
            text.push_str(": ");
            text.push_str(&shown(directory));
            text.push_str(if listed {
                " is on PATH, but not first"
            } else {
                " is not on PATH"
            });
            "cash puts it first only when it is not on PATH yet: a startup file such as \
             ~/.bashrc, or the program that started cash, put something before it"
                .to_owned()
        }
    };
    Finding::warn(text, Some(fix))
}

/// Whether a new window finds `cash`: the shells' line is about programs started from
/// cash, so a portable cash whose directory is on no PATH can pass there. This line asks whether the directory that stands for this `cash.exe` (`current`
/// for an installed one, Scoop's shims for Scoop's, its own for a portable one) is on the
/// user or the machine PATH.
fn check_own_path(findings: &mut Vec<Finding>) {
    let Some(report) = crate::own_path::doctor_report() else {
        return;
    };
    findings.push(if report.ok {
        Finding::ok(report.detail)
    } else {
        Finding::note(report.detail, report.fix.map(|fix| typed(&fix)))
    });
}

/// What cash's `sudo` runs through: cash itself, in this terminal, UAC asking each time,
/// or another account's password for `sudo -u USER`.
fn check_sudo(findings: &mut Vec<Finding>) {
    findings.push(Finding::ok(
        "sudo elevates, and runs as another account, in this terminal by itself",
    ));
    check_sudo_accounts(findings);
}

/// What `sudo` and `su` depend on beyond the tool: whether this account is an
/// administrator, and whether other accounts can start this cash.
fn check_sudo_accounts(findings: &mut Vec<Finding>) {
    // A standard account elevates as the administrator who approves.
    if cash_win32::account::is_administrator() == Some(false) {
        findings.push(Finding::note(
            "this account is not an administrator: UAC asks an administrator to approve, and \
             the command runs as that administrator, with their files and ~",
            None,
        ));
    }

    // `su USER` and `sudo -u USER` start cash as that account, which needs to read it.
    if let Ok(exe) = std::env::current_exe()
        && cash_win32::account::may_execute(&exe, None) == Some(false)
    {
        findings.push(Finding::note(
            format!(
                "only you and administrators can read this cash.exe, so {} and {} cannot \
                 start it as another account",
                typed("su USER"),
                typed("sudo -u USER")
            ),
            Some(grant_to_every_account(&exe)),
        ));
    }
}

/// The command that lets every account read and run this cash: the Users group granted
/// read and execute on the directory that holds every version (the one with `current` in it,
/// Scoop's or the installer's), inherited, so a version installed later has it too. It
/// needs no administrator, as the directory is the user's own.
fn grant_to_every_account(exe: &Path) -> String {
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let root = cash_win32::install_layout::layout(&exe, cash_win32::junction::is_junction)
        .and_then(|layout| Some(layout.current.parent()?.to_path_buf()))
        .or_else(|| Some(exe.parent()?.to_path_buf()))
        .unwrap_or_default();
    // Breakable between its arguments, a narrow window being no wider than the command.
    let directory = unbroken(&format!("'{}'", cash_win32::path::render(&root)));
    format!(
        "let every account run it, and each version after, as you:\t\
         {BOLD}icacls {directory} /grant '*S-1-5-32-545:(OI)(CI)RX'{UNBOLD}"
    )
}

/// Scoop installs the command-line tools the rest of this report and cash's hints name,
/// so its absence is a warning, given first (the user, 2026-10-24). Its own one-line
/// installer is PowerShell's, so it is given as cash runs it, with the execution policy
/// for that one PowerShell: Windows' default refuses the installer ("PowerShell requires
/// an execution policy in `[Unrestricted, RemoteSigned, ByPass]`"), as the setup's Scoop
/// task already allows for.
fn check_scoop(findings: &mut Vec<Finding>, entries: &[PathBuf], pathext: &[String], cwd: &Path) {
    findings.push(if resolve("scoop", entries, pathext, cwd).is_some() {
        Finding::ok("Scoop installs command-line tools: scoop install NAME")
    } else {
        Finding::warn(
            "Scoop not found: the easiest way to install command-line tools (git, jq, rg...)",
            Some(format!(
                "install it:\t{}",
                typed(r#"powershell -ExecutionPolicy Bypass -c "irm get.scoop.sh | iex""#)
            )),
        )
    });
}

/// git is vital to most work in a shell, so its absence is a warning (the user,
/// 2026-10-24). Either package is Git for Windows, git with Git Bash and its tools; Scoop
/// first, as this report recommends it, winget for one without.
fn check_git(findings: &mut Vec<Finding>, entries: &[PathBuf], pathext: &[String], cwd: &Path) {
    findings.push(match resolve("git", entries, pathext, cwd) {
        Some(git) => Finding::ok(format!("git: {}", cash_win32::path::render(git.target()))),
        None => Finding::warn(
            "git not found: Git for Windows brings git, and Git Bash with its tools",
            Some(format!(
                "install it:\t{}, or {}",
                typed("scoop install git"),
                typed("winget install Git.Git")
            )),
        ),
    });
}

/// carapace gives Tab completion, with descriptions, for the commands that bring none of
/// their own (D63). Optional, so its absence is a note, never a warning.
fn check_carapace(
    findings: &mut Vec<Finding>,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) {
    let beside_cash = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("carapace.exe")))
        .filter(|path| path.is_file());
    let found = beside_cash.is_some() || resolve("carapace", entries, pathext, cwd).is_some();

    findings.push(if found {
        Finding::ok("Tab completion from carapace: git, winget, docker and 700 more")
    } else {
        Finding::note(
            "no carapace: Tab completes files, commands and variables, and what completion \
             scripts you source",
            Some(format!(
                "for 700 more commands, with descriptions:\t{}",
                typed("scoop bucket add extras; scoop install extras/carapace-bin")
            )),
        )
    });
}

fn check_commands(
    findings: &mut Vec<Finding>,
    builtins: &std::collections::HashSet<String>,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) {
    for (command, note) in EXPECTED {
        // cash's own answer wins, and needs no advice about installing anything.
        if builtins.contains(*command) {
            findings.push(Finding::ok(format!("{command} is built in")));
            continue;
        }

        let Some(dispatch) = resolve(command, entries, pathext, cwd) else {
            findings.push(Finding::warn(
                format!("{command} not found: {note}"),
                Some(typed(&suggest_install(command))),
            ));
            continue;
        };

        let target = dispatch.target().to_path_buf();
        let (level, text, fix) = describe(command, &target, entries, pathext, cwd);
        findings.push(Finding::new(level, text, fix));
    }
}

/// Describe where a command actually came from, and whether that is a problem.
fn describe(
    command: &str,
    target: &Path,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) -> (Level, String, Option<String>) {
    let found = shown(target);

    // A Store alias whose app is not installed opens the Microsoft Store instead of
    // running — the notorious `python` behaviour (D46). They are 0-byte reparse points.
    if is_store_alias(target) {
        return (
            Level::Warn,
            format!("{command} is {found}, a Microsoft Store alias (0 bytes)"),
            Some(
                "if the app is not installed this opens the Store instead of running; \
                 disable it under Settings > Apps > Advanced app settings > App execution aliases"
                    .into(),
            ),
        );
    }

    // DOS-lineage tools in System32 shadow their Unix namesakes whenever System32 comes
    // earlier on PATH, which it almost always does. Checked here so each command gets
    // exactly one verdict rather than a contradictory pair.
    if is_system32(target) && DOS_SHADOWED.contains(&command) {
        return (
            Level::Warn,
            format!("{command} is {found}, the DOS tool, not the Unix one"),
            Some(dos_fix(command)),
        );
    }

    // Scoop shims carry a sibling .shim naming their real target, which is how a
    // BusyBox applet can masquerade as `sed`.
    if let Some(real) = shim_target(target) {
        let real_name = real.file_name().map(|n| n.to_string_lossy().to_lowercase());
        if real_name.as_deref() == Some("busybox.exe") {
            let reason =
                busybox_breakage(command).map_or_else(String::new, |(why, _)| format!(": {why}"));
            return (
                Level::Warn,
                format!("{command} is {found}, a BusyBox applet{reason}"),
                Some(busybox_fix(command, target, entries, pathext, cwd)),
            );
        }
        return (
            Level::Note,
            format!("{command} is {found}, a shim for {}", shown(&real)),
            None,
        );
    }

    (Level::Ok, format!("{command} is {found}"), None)
}

/// Whether a file is a Microsoft Store App Execution Alias (D46).
fn is_store_alias(path: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    // 0 bytes plus a reparse point is the AppExecLink signature. Checking the size alone
    // would be too eager; checking the reparse attribute alone would catch symlinks.
    metadata.len() == 0 && metadata.file_type().is_symlink()
        || (metadata.len() == 0
            && path
                .to_string_lossy()
                .to_lowercase()
                .contains("windowsapps"))
}

/// If a path is a Scoop shim, the executable it really points at.
fn shim_target(path: &Path) -> Option<PathBuf> {
    cash_win32::scoop::shim_target(path)
}

/// How to install `command`: the table of `help tools`, which the prompt's hint for a
/// missing command reads too, so the two cannot disagree; a name it lacks falls back to
/// what the bundled tools' sources are.
fn suggest_install(command: &str) -> String {
    cash_builtins::helpdocs::install_hint(command).unwrap_or_else(|| match command {
        "awk" => "scoop install gawk".into(),
        "sed" => "scoop install sed".into(),
        // Everything else in EXPECTED is coreutils, findutils or grep, all of which
        // Microsoft bundles together.
        _ => "winget install Microsoft.Coreutils".into(),
    })
}

/// BusyBox applets that break scripts written for the GNU tools, each with what breaks
/// and where the full tool comes from. Curated rather than every applet (research/
/// busybox-gap-analysis.md, Q10): BusyBox `cat` is reduced too, but nothing notices.
/// Each reason was checked against BusyBox 1.38 (the Scoop build) when this was written.
const BUSYBOX_BREAKS: &[(&str, &str, &str)] = &[
    (
        "grep",
        "no -P, no --include",
        "winget install Microsoft.Coreutils",
    ),
    (
        "egrep",
        "no -P, no --include (it is BusyBox grep)",
        "winget install Microsoft.Coreutils",
    ),
    (
        "fgrep",
        "no --include (it is BusyBox grep)",
        "winget install Microsoft.Coreutils",
    ),
    (
        "make",
        "$(shell ...) expands to nothing, so GNU makefiles misbuild",
        "scoop install make",
    ),
    // BusyBox's `nc` has no -z, so `nc -z host port` port checks failed; cash carries
    // its own `nc` now, so the shim is never reached. The same for `tar` (no
    // --transform) and `xz` (decompressing only), which cash carries itself now.
    ("wget", "-T (timeout) crashes it", "scoop install wget"),
];

/// What breaks in BusyBox's `command`, and how to get the full tool, if it is listed.
fn busybox_breakage(command: &str) -> Option<(&'static str, &'static str)> {
    BUSYBOX_BREAKS
        .iter()
        .find(|(name, _, _)| *name == command)
        .map(|(_, why, install)| (*why, *install))
}

/// Whether `target` is a Scoop shim for BusyBox.
fn is_busybox(target: &Path) -> bool {
    shim_target(target).is_some_and(|real| {
        real.file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("busybox.exe"))
    })
}

/// The first copy of `command` further down `PATH` that is not BusyBox, if any: often
/// Git for Windows has the GNU tool, only later on `PATH` than Scoop's shims.
fn later_full_copy(
    command: &str,
    shim: &Path,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) -> Option<PathBuf> {
    entries.iter().find_map(|entry| {
        let found = resolve(command, std::slice::from_ref(entry), pathext, cwd)?;
        let target = found.target().to_path_buf();
        (target != shim && !is_busybox(&target)).then_some(target)
    })
}

/// How to get the full tool: move an existing copy ahead of the shim, or install one.
fn busybox_fix(
    command: &str,
    shim: &Path,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) -> String {
    if let Some(full) = later_full_copy(command, shim, entries, pathext, cwd) {
        let dir = full.parent().map_or_default(pasted);
        let shim_dir = shim.parent().map_or_default(pasted);
        return format!(
            "{} is the full tool, later on PATH: put {dir} before {shim_dir}",
            pasted(&full)
        );
    }
    busybox_breakage(command).map_or_else(
        || "install the GNU tool".to_owned(),
        |(_, how)| format!("install the full tool:\t{}", typed(how)),
    )
}

/// BusyBox applets on `PATH` for the listed tools that cash does not carry itself.
/// Names in `EXPECTED` were already judged, with the same reason, by `describe`.
fn check_busybox(
    findings: &mut Vec<Finding>,
    builtins: &std::collections::HashSet<String>,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) {
    for (command, why, _) in BUSYBOX_BREAKS {
        if builtins.contains(*command) || EXPECTED.iter().any(|(name, _)| name == command) {
            continue;
        }
        let Some(dispatch) = resolve(command, entries, pathext, cwd) else {
            continue;
        };
        let target = dispatch.target().to_path_buf();
        if !is_busybox(&target) {
            continue;
        }
        findings.push(Finding::warn(
            format!("{command} is {}, a BusyBox applet: {why}", shown(&target)),
            Some(busybox_fix(command, &target, entries, pathext, cwd)),
        ));
    }
}

/// Whether a path lives in System32.
fn is_system32(path: &Path) -> bool {
    let text = path.to_string_lossy().to_lowercase().replace('\\', "/");
    text.contains("/windows/system32")
}

/// DOS-lineage tools in System32 that shadow their Unix namesakes when System32 comes
/// earlier on `PATH` — which it almost always does.
const DOS_SHADOWED: &[&str] = &["find", "sort", "more"];

/// What to do about a DOS tool that answers to a Unix name.
fn dos_fix(command: &str) -> String {
    format!("{command} with Unix syntax fails there; put your Unix tools ahead of System32 on PATH")
}

fn check_dos_shadowing(
    findings: &mut Vec<Finding>,
    builtins: &std::collections::HashSet<String>,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) {
    for command in DOS_SHADOWED {
        // A builtin cannot be shadowed: PATH is never consulted for it. Warning that
        // System32's `more.com` shadows `more` was exactly wrong once cash carried its
        // own pager — the DOS tool is the one being shadowed.
        if builtins.contains(*command) {
            continue;
        }

        // Anything in EXPECTED already received a single merged verdict from
        // describe(). Reporting it again here produced two contradictory lines for
        // `find` and `sort` — one "ok", one "WARN" — which is worse than either alone.
        if EXPECTED.iter().any(|(name, _)| name == command) {
            continue;
        }

        let Some(dispatch) = resolve(command, entries, pathext, cwd) else {
            continue;
        };
        let target = dispatch.target();

        if is_system32(target) {
            findings.push(Finding::warn(
                format!(
                    "{command} is {}, the DOS tool, not the Unix one",
                    shown(target)
                ),
                Some(dos_fix(command)),
            ));
        }
    }
}

/// System32 tools cash shadows on purpose, and how its own one differs.
const DELIBERATE_SHADOWS: &[(&str, &str)] = &[
    ("ping", "Linux flags: -c is the count, -n is numeric output"),
    ("tar", "GNU tar's options and messages, not bsdtar's"),
    ("reset", "resets the terminal, not a Remote Desktop session"),
    ("where", "options with -, not /, and C:/ paths"),
];

/// Names cash answers although System32 has a program of the same name with other
/// flags, in one note. Reported so that nobody is surprised, and so that a `ping -n 3`
/// habit has somewhere to learn where `ping.exe` went.
fn check_deliberate_shadows(
    findings: &mut Vec<Finding>,
    builtins: &std::collections::HashSet<String>,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) {
    let mut rows = Vec::new();
    let mut example = None;
    for (command, how) in DELIBERATE_SHADOWS {
        if !builtins.contains(*command) {
            continue;
        }
        let Some(dispatch) = resolve(command, entries, pathext, cwd) else {
            continue;
        };
        let target = dispatch.target();
        if !is_system32(target) {
            continue;
        }
        example.get_or_insert_with(|| (*command, typed(&cash_win32::path::render(target))));
        rows.push(((*command).to_owned(), (*how).to_owned()));
    }
    let Some((command, path)) = example else {
        return;
    };
    let names: Vec<String> = rows.iter().map(|(name, _)| name.clone()).collect();
    let (text, which) = if rows.len() == 1 {
        (
            format!("{command} is cash's own, ahead of System32's:"),
            command.to_owned(),
        )
    } else {
        (
            format!("{} are cash's own, ahead of System32's:", join_and(&names)),
            "one".to_owned(),
        )
    };
    findings.push(Finding {
        level: Level::Note,
        text,
        rows,
        fix: Some(format!(
            "run Windows' {which} by its path:\t{path}\nor switch cash's off:\t{}",
            typed(&format!("enable -n {command}"))
        )),
    });
}

/// Programs outside System32 that cash's own commands shadow on purpose, and how its own
/// differ: 7-Zip and RAR from Scoop or their installers, figlet from Scoop.
const PROGRAM_SHADOWS: &[(&str, &str)] = &[
    (
        "7z",
        "7-Zip 26.03's options and words, LF and / in what it prints",
    ),
    ("7za", "the same, under 7-Zip's standalone name"),
    (
        "rar",
        "WinRAR 7.23's commands and words, LF and / in what it prints",
    ),
    ("unrar", "the same, UnRAR's commands only"),
    (
        "figlet",
        "FIGlet 2.2.5's options with toilet's, Unicode input, 23 fonts built in",
    ),
];

/// Names cash answers although a program elsewhere on `PATH` has them, in one note.
fn check_program_shadows(
    findings: &mut Vec<Finding>,
    builtins: &std::collections::HashSet<String>,
    entries: &[PathBuf],
    pathext: &[String],
    cwd: &Path,
) {
    let found: Vec<(&str, &str, PathBuf)> = PROGRAM_SHADOWS
        .iter()
        .filter(|(command, _)| builtins.contains(*command))
        .filter_map(|&(command, how)| {
            let dispatch = resolve(command, entries, pathext, cwd)?;
            let target = dispatch.target();
            (!is_system32(target)).then(|| (command, how, target.to_path_buf()))
        })
        .collect();
    findings.extend(program_shadows_note(&found));
}

/// The note for the programs found: the first named by its path, to run it by.
fn program_shadows_note(found: &[(&str, &str, PathBuf)]) -> Option<Finding> {
    let (command, _, path) = found.first()?;
    let names: Vec<String> = found
        .iter()
        .map(|(name, _, _)| (*name).to_owned())
        .collect();
    let text = if found.len() == 1 {
        format!("{command} is cash's own, ahead of {}:", shown(path))
    } else {
        format!(
            "{} are cash's own, ahead of the programs on PATH:",
            join_and(&names)
        )
    };
    Some(Finding {
        level: Level::Note,
        text,
        rows: found
            .iter()
            .map(|(name, how, _)| ((*name).to_owned(), (*how).to_owned()))
            .collect(),
        fix: Some(format!(
            "run the program by its path:\t{}\nor switch cash's off:\t{}",
            typed(&cash_win32::path::render(path)),
            typed(&format!("enable -n {command}"))
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_7_zip_on_path_is_named_by_its_path() {
        let path = PathBuf::from(r"C:\Tools\7-Zip\7z.exe");
        let note = program_shadows_note(&[("7z", "how", path)]);
        assert_eq!(
            note.as_ref().map(|n| n.text.as_str()),
            Some("7z is cash's own, ahead of C:/Tools/7-Zip/7z.exe:")
        );
        assert_eq!(
            note.as_ref().map(|n| n.rows.clone()),
            Some(vec![("7z".to_owned(), "how".to_owned())])
        );
        let fix = note
            .and_then(|n| n.fix)
            .map(|f| paint(&f, false).replace(NO_BREAK, " "));
        assert_eq!(
            fix.as_deref(),
            Some(
                "run the program by its path:\tC:/Tools/7-Zip/7z.exe\n\
                 or switch cash's off:\tenable -n 7z"
            )
        );
        assert!(program_shadows_note(&[]).is_none());
    }

    fn note_with_rows() -> Finding {
        Finding {
            level: Level::Note,
            text: "ping, reset and where are cash's own, ahead of System32's:".into(),
            rows: vec![
                (
                    "ping".into(),
                    "Linux flags: -c is the count, -n is numeric output".into(),
                ),
                (
                    "reset".into(),
                    "resets the terminal, not a Remote Desktop session".into(),
                ),
            ],
            fix: Some(format!(
                "run Windows' one by its path:\t{}\nor switch cash's off:\t{}",
                typed("C:/WINDOWS/system32/PING.EXE"),
                typed("enable -n ping")
            )),
        }
    }

    /// The report as a pipe or a file gets it: no colours.
    fn plain(header: &str, findings: &[Finding], width: usize) -> String {
        paint(&render(header, findings, width), false)
    }

    #[test]
    fn the_shells_line_names_what_a_program_gets() {
        let said = |others: &[(&str, Option<PathBuf>)], place| {
            let finding = shells_finding(others, place);
            let plain = |text: &str| paint(text, false).replace(NO_BREAK, " ");
            (
                finding.level,
                plain(&finding.text),
                finding.fix.as_deref().map(plain),
            )
        };
        assert_eq!(
            said(&[], None),
            (
                Level::Ok,
                "sh and bash on PATH are this cash, for programs started from cash too".to_owned(),
                None
            )
        );
        let wsl = PathBuf::from(r"C:\WINDOWS\system32\bash.exe");
        assert_eq!(
            said(&[("bash", Some(wsl)), ("sh", None)], None),
            (
                Level::Warn,
                "a program started from cash gets WSL's bash.exe for bash and nothing for sh"
                    .to_owned(),
                Some(
                    "make cash's own, first on PATH from its next start:\tcash --agent-bash"
                        .to_owned()
                )
            )
        );
        // The links are there: PATH is what is wrong.
        let directory = Path::new(r"D:\cash\agent");
        let git = PathBuf::from(r"D:\Git\usr\bin\sh.exe");
        for (listed, how) in [(true, "on PATH, but not first"), (false, "not on PATH")] {
            let (level, text, fix) = said(&[("sh", Some(git.clone()))], Some((directory, listed)));
            assert_eq!(level, Level::Warn);
            assert_eq!(
                text,
                format!(
                    "a program started from cash gets D:/Git/usr/bin/sh.exe for sh: \
                     D:/cash/agent is {how}"
                )
            );
            assert!(
                fix.is_some_and(|fix| fix.starts_with("cash puts it first only when")),
                "{how}"
            );
        }
    }

    #[test]
    fn what_passed_comes_first_then_each_note_with_its_rows_and_fix() {
        let findings = [
            Finding::ok("sh and bash on PATH are this cash, for programs started from cash too"),
            note_with_rows(),
            Finding::ok("~/scoop/shims is on your user PATH"),
        ];
        let report = plain("cash 1.2.3 in ~/scoop/apps/cash/current", &findings, 80);
        assert_eq!(
            report,
            "cash doctor · cash 1.2.3 in ~/scoop/apps/cash/current\n\
             \n  ok    sh and bash on PATH are this cash, for programs started from cash too\
             \n  ok    ~/scoop/shims is on your user PATH\
             \n\
             \n  note  ping, reset and where are cash's own, ahead of System32's:\
             \n          ping   Linux flags: -c is the count, -n is numeric output\
             \n          reset  resets the terminal, not a Remote Desktop session\
             \n        → run Windows' one by its path:  C:/WINDOWS/system32/PING.EXE\
             \n        → or switch cash's off:          enable -n ping\
             \n\
             \nNo problems found.\n"
        );
    }

    #[test]
    fn on_a_terminal_the_markers_are_coloured_and_what_to_type_is_bold() {
        let report = paint(
            &render("cash 1.2.3", &[Finding::ok("fine"), note_with_rows()], 80),
            true,
        );
        assert!(report.contains("  \x1b[32mok  \x1b[0m  fine"), "{report:?}");
        assert!(report.contains("  \x1b[36mnote\x1b[0m  ping"), "{report:?}");
        assert!(
            report.contains("\x1b[1menable -n ping\x1b[22m"),
            "{report:?}"
        );
        let warn = paint(&render("cash 1.2.3", &[Finding::warn("w", None)], 80), true);
        assert!(warn.contains("\x1b[1;33mWARN\x1b[0m"), "{warn:?}");
    }

    #[test]
    fn warnings_come_before_notes_and_are_counted() {
        let findings = [
            Finding::note("a note", None),
            Finding::warn("first warning", Some("its fix".into())),
            Finding::warn("second warning", None),
        ];
        let report = plain("cash 1.2.3", &findings, 80);
        assert_eq!(
            report,
            "cash doctor · cash 1.2.3\n\
             \n  WARN  first warning\
             \n        → its fix\
             \n\
             \n  WARN  second warning\
             \n\
             \n  note  a note\
             \n\
             \n2 warnings: cash works regardless, but scripts may get quietly wrong answers\
             \nfrom the tools above.\n"
        );
        let one = plain("cash 1.2.3", &[Finding::warn("w", None)], 80);
        assert!(one.contains("\n1 warning: cash works"), "{one}");
    }

    #[test]
    fn every_line_ends_before_the_last_column_and_wraps_under_its_text() {
        let findings = [
            Finding::ok(
                "211 commands built in; 151 tool links in ~/scoop/persist/cash/bin and more \
                 words to wrap",
            ),
            note_with_rows(),
            Finding::note(
                "only you and administrators can read this cash.exe, so su USER and sudo -u \
                 USER cannot start it as another account",
                Some(grant_to_every_account(Path::new(r"C:\cash\cash.exe"))),
            ),
        ];
        for width in [40, 60, 80] {
            let report = plain("cash 1.2.3 in ~/scoop/apps/cash/current", &findings, width);
            for line in report.lines() {
                assert!(line.width() < width, "{width}: {line:?}\n{report}");
            }
            // A wrapped ok line goes on under its text, a fix under the arrow's text,
            // and a row's meaning under the meanings.
            assert!(report.contains("\n        "), "{report}");
            assert!(report.contains("\n          "), "{report}");
        }
        let narrow = plain("cash 1.2.3", &findings, 40);
        assert!(
            narrow.contains("\n          ping   Linux flags: -c is the\n                 count,"),
            "{narrow}"
        );
    }

    #[test]
    fn a_path_with_spaces_is_never_cut_at_them() {
        let path = Path::new(r"C:\Program Files\Git\usr\bin\bash.exe");
        let findings = [Finding::ok(format!(
            "the shell that a program started from there gets is {}",
            shown_from(path, None).replace(' ', &NO_BREAK.to_string())
        ))];
        let report = plain("cash 1.2.3", &findings, 60);
        assert!(
            report.contains("\n        C:/Program Files/Git/usr/bin/bash.exe\n"),
            "{report}"
        );
        assert!(!report.contains(NO_BREAK), "{report:?}");
        assert_eq!(pasted(path), "C:/Program\u{a0}Files/Git/usr/bin/bash.exe");
    }

    #[test]
    fn the_grant_lets_every_account_run_the_directory_that_holds_cash() {
        // No `current` junction here, so the directory is cash's own; Scoop's and the
        // installer's give the directory that holds `current` instead.
        let fix = grant_to_every_account(Path::new(r"C:\Tools\cash\cash.exe"));
        let fix = paint(&fix, false).replace(NO_BREAK, " ");
        assert_eq!(
            fix,
            "let every account run it, and each version after, as you:\t\
             icacls 'C:/Tools/cash' /grant '*S-1-5-32-545:(OI)(CI)RX'"
        );
    }

    #[test]
    fn a_word_longer_than_the_line_has_one_of_its_own() {
        assert_eq!(
            wrap("  ", "    ", "a C:/a/very/long/path/name b", 12),
            ["  a", "    C:/a/very/long/path/name", "    b"]
        );
        assert_eq!(wrap("> ", "  ", "", 10), ["> "]);
    }

    #[test]
    fn lists_read_as_prose() {
        let list =
            |items: &[&str]| join_and(&items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(list(&[]), "");
        assert_eq!(list(&["ping"]), "ping");
        assert_eq!(list(&["ping", "reset"]), "ping and reset");
        assert_eq!(list(&["ping", "reset", "where"]), "ping, reset and where");
    }

    #[test]
    fn a_path_under_home_starts_with_a_tilde() {
        let home = Path::new(r"C:\Users\me");
        assert_eq!(
            shown_from(Path::new(r"C:\Users\me\scoop\shims"), Some(home)),
            "~/scoop/shims"
        );
        assert_eq!(shown_from(Path::new(r"c:\users\ME"), Some(home)), "~");
        assert_eq!(
            shown_from(
                Path::new(r"\\?\C:\Users\me\x"),
                Some(Path::new("C:/Users/me/"))
            ),
            "~/x"
        );
        // Another directory that only starts with the same letters is not under home.
        assert_eq!(
            shown_from(Path::new(r"C:\Users\meg\x"), Some(home)),
            "C:/Users/meg/x"
        );
        assert_eq!(
            shown_from(Path::new(r"C:\WINDOWS\system32\PING.EXE"), Some(home)),
            "C:/WINDOWS/system32/PING.EXE"
        );
        assert_eq!(
            shown_from(Path::new(r"C:\Users\me\x"), None),
            "C:/Users/me/x"
        );
    }
}
