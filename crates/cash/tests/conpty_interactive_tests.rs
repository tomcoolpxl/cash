//! Native Win32 ConPTY interactive tests for cash.
//!
//! Spawns real `cash.exe` attached to a genuine Windows Pseudo Console (ConPTY)
//! with real terminal geometry (80x25), real VT100 / ANSI escape sequences,
//! and raw character I/O.

// A test starts the programs it checks directly; the rule that cash's own code starts
// every program through `cash_win32::spawn` (clippy.toml) is not for it.
#![allow(clippy::disallowed_methods)]
#![allow(
    clippy::tests_outside_test_module,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::needless_raw_string_hashes,
    clippy::single_char_pattern,
    clippy::literal_string_with_formatting_args,
    reason = "Integration tests test the compiled binary and assert loudly on failure."
)]

use cash_win32::conpty::ConPtySession;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CASH: &str = env!("CARGO_BIN_EXE_cash");

fn start_interactive_cash() -> ConPtySession {
    let cash_path = PathBuf::from(CASH);
    assert!(
        cash_path.exists(),
        "cash binary not found: {}",
        cash_path.display()
    );

    // Start cash with isolated flags and basic backend for automated ConPTY testing: no
    // startup file of whoever runs the tests, whose history format or banner would change
    // what the screen shows.
    ConPtySession::start(
        &cash_path,
        &[
            "--noprofile",
            "--norc",
            "--no-config",
            "--disable-bracketed-paste",
            "--disable-color",
            "--input-backend=basic",
            "-i",
        ],
        Some(&[("HISTFILE", ""), ("CASH_NO_OFFER", "1")]),
    )
    .expect("failed to start cash.exe attached to Win32 ConPTY")
}

/// Like [`start_interactive_cash`], on the reedline backend a user gets by default.
///
/// The session's environment is only what is listed here, so `TEMP` is passed on: without
/// it Windows puts temporary files in the Windows directory, where `fc` may not write.
fn start_reedline_cash() -> ConPtySession {
    let temp = std::env::temp_dir();
    let temp = temp.to_string_lossy();
    ConPtySession::start(
        &PathBuf::from(CASH),
        &[
            "--noprofile",
            "--norc",
            "--no-config",
            "--disable-color",
            "--input-backend=reedline",
            "-i",
        ],
        Some(&[
            ("HISTFILE", ""),
            ("PS1", "PROMPT$ "),
            ("CASH_NO_OFFER", "1"),
            ("TEMP", &temp),
        ]),
    )
    .expect("failed to start cash.exe attached to Win32 ConPTY")
}

/// A PowerShell script that leaves the console as a program that went wrong does, each
/// action exiting without putting anything back:
///
/// - `break` leaves it as `k3d cluster create` did (2026-09-29), and worse: VT input on,
///   VT processing off, line feeds no longer returning to the margin, code page 437;
/// - `alt` dies in the alternate screen of a full-screen program;
/// - `region` leaves a scroll region of rows 3 to 8;
/// - `mouse` takes the mouse as crossterm's mouse capture does, turning quick edit off;
/// - `early` turns VT input on and waits while keys are typed ahead;
/// - `input` prints the console's input mode, and anything else its state.
const CONSOLE_STATE_PS1: &str = r#"param([string]$What, [string]$Helper)
Add-Type -Path $Helper
$e = [char]27
switch ($What) {
    'break' { [ConsoleState]::Break(); [Console]::Out.WriteLine('BROKE_IT') }
    'alt' {
        [Console]::Out.Write("$e[?1049h$e[2J$e[5;10HFULL_SCREEN_TEXT$e[20;1H")
        [Console]::Out.WriteLine('LEFT_IN_FULL_SCREEN')
    }
    'region' { [Console]::Out.Write("$e[3;8r"); [Console]::Out.WriteLine('REGION_SET') }
    'mouse' { [ConsoleState]::TakeMouse(); [Console]::Out.WriteLine('TOOK_THE_MOUSE') }
    'early' {
        [ConsoleState]::VtInput()
        [Console]::Out.WriteLine('TYPE_NOW')
        Start-Sleep -Milliseconds 2500
    }
    'input' { [Console]::Out.WriteLine('INPUT_MODE=' + [ConsoleState]::Input()) }
    default { [Console]::Out.WriteLine('STATE ' + [ConsoleState]::Report()) }
}
"#;

/// The C# helper of [`CONSOLE_STATE_PS1`], compiled once by [`console_state_helper`].
const CONSOLE_STATE_CS: &str = r#"using System;
using System.Runtime.InteropServices;
public static class ConsoleState {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr CreateFileW(string n, uint a, uint s, IntPtr sa, uint d, uint f, IntPtr t);
    [DllImport("kernel32.dll")] static extern bool GetConsoleMode(IntPtr h, out uint m);
    [DllImport("kernel32.dll")] static extern bool SetConsoleMode(IntPtr h, uint m);
    [DllImport("kernel32.dll")] static extern bool SetConsoleCP(uint cp);
    [DllImport("kernel32.dll")] static extern bool SetConsoleOutputCP(uint cp);
    [DllImport("kernel32.dll")] static extern uint GetConsoleCP();
    [DllImport("kernel32.dll")] static extern uint GetConsoleOutputCP();
    static IntPtr Open(string n) { return CreateFileW(n, 0xC0000000u, 3, IntPtr.Zero, 3, 0, IntPtr.Zero); }
    public static void Break() {
        uint m;
        IntPtr i = Open("CONIN$"); GetConsoleMode(i, out m); SetConsoleMode(i, m | 0x200u);
        IntPtr o = Open("CONOUT$"); GetConsoleMode(o, out m); SetConsoleMode(o, (m & ~0x4u) | 0x8u);
        SetConsoleCP(437); SetConsoleOutputCP(437);
    }
    public static void VtInput() {
        uint m; IntPtr i = Open("CONIN$"); GetConsoleMode(i, out m); SetConsoleMode(i, m | 0x200u);
    }
    public static void TakeMouse() { SetConsoleMode(Open("CONIN$"), 0x98u); }
    public static string Input() {
        uint i; GetConsoleMode(Open("CONIN$"), out i); return "0x" + i.ToString("X4");
    }
    public static string Report() {
        uint i, o;
        GetConsoleMode(Open("CONIN$"), out i); GetConsoleMode(Open("CONOUT$"), out o);
        return "vt_input=" + ((i & 0x200u) != 0) + " vt_output=" + ((o & 0x4u) != 0)
            + " no_auto_return=" + ((o & 0x8u) != 0) + " cp=" + GetConsoleCP() + "/" + GetConsoleOutputCP();
    }
}
"#;

/// The compiled [`CONSOLE_STATE_CS`] for `pwsh`, made once and kept in the temporary
/// directory under a name its source and PowerShell decide, for every test process to load.
///
/// The script compiled it with `Add-Type` on each start: half a second to a second here,
/// and on a fresh CI runner, with Roslyn cold and the new files scanned, more than the 30 s
/// the tests wait for the script's marker (runs 37953062174 and 37963172593, 2026-10-09).
/// Compiled here, before the ConPTY starts, that first start has a budget of its own, and
/// says how long it took.
fn console_state_helper(pwsh: &Path) -> PathBuf {
    // FNV-1a, stable from one build to the next.
    let key = CONSOLE_STATE_CS
        .bytes()
        .chain(pwsh.to_string_lossy().bytes())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    let temp = std::env::temp_dir();
    let dll = temp.join(format!("cash-console-state-{key:016x}.dll"));
    if dll.is_file() {
        return dll;
    }
    let pid = std::process::id();
    let source = temp.join(format!("cash-console-state-{key:016x}-{pid}.cs"));
    let partial = temp.join(format!("cash-console-state-{key:016x}-{pid}.dll"));
    std::fs::write(&source, CONSOLE_STATE_CS).unwrap();
    let started = std::time::Instant::now();
    let mut compile = std::process::Command::new(pwsh)
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"])
        .arg(format!(
            "Add-Type -Path '{}' -OutputAssembly '{}'",
            source.display(),
            partial.display()
        ))
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("start PowerShell to compile the console helper");
    let status = loop {
        if let Some(status) = compile.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(180) {
            let _ = compile.kill();
            panic!("PowerShell did not compile the console helper in 180 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = std::fs::remove_file(&source);
    assert!(
        status.success(),
        "PowerShell could not compile the console helper"
    );
    eprintln!(
        "compiled the console helper in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    // Another test process may have put it there first; either one will do.
    if std::fs::rename(&partial, &dll).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    dll
}

/// A reedline cash on a ConPTY that runs [`CONSOLE_STATE_PS1`], with the environment
/// PowerShell needs to start at all.
struct ConsoleStateSession {
    session: ConPtySession,
    dir: PathBuf,
    pwsh: PathBuf,
    helper: PathBuf,
}

impl ConsoleStateSession {
    fn start(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("cash-console-state-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("console-state.ps1"), CONSOLE_STATE_PS1).unwrap();

        // PowerShell 7 when installed, as on GitHub's runners; Windows PowerShell otherwise,
        // on the drive Windows is on.
        let system_root = cash_win32::fs::windows_directory()
            .to_string_lossy()
            .into_owned();
        let pwsh = std::env::var("ProgramFiles")
            .map(|files| PathBuf::from(files).join(r"PowerShell\7\pwsh.exe"))
            .ok()
            .filter(|pwsh| pwsh.is_file())
            .unwrap_or_else(|| {
                PathBuf::from(&system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
            });
        let helper = console_state_helper(&pwsh);

        let temp = std::env::temp_dir();
        let temp = temp.to_string_lossy();
        let path = std::env::var("PATH").unwrap_or_default();
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let profile = std::env::var("USERPROFILE").unwrap_or_default();
        let mut session = ConPtySession::start(
            &PathBuf::from(CASH),
            &[
                "--noprofile",
                "--norc",
                "--no-config",
                "--disable-color",
                "--input-backend=reedline",
                "-i",
            ],
            Some(&[
                ("HISTFILE", ""),
                ("PS1", "PROMPT$ "),
                ("CASH_NO_OFFER", "1"),
                ("TEMP", &temp),
                ("TMP", &temp),
                ("SystemRoot", &system_root),
                ("PATH", &path),
                ("LOCALAPPDATA", &local),
                // PowerShell needs the real one; cash keeps no records in it.
                ("CASH_NO_RECORDS", "1"),
                ("USERPROFILE", &profile),
            ]),
        )
        .expect("failed to start cash.exe attached to Win32 ConPTY");
        session
            .expect("PROMPT$", Duration::from_secs(10))
            .expect("prompt displayed");
        Self {
            session,
            dir,
            pwsh,
            helper,
        }
    }

    /// Types the command line that runs the script's action `what`.
    fn run(&mut self, what: &str) {
        let line = format!(
            "'{}' -NoProfile -ExecutionPolicy Bypass -File '{}' {what} '{}'\r",
            self.pwsh.display(),
            self.dir.join("console-state.ps1").display(),
            self.helper.display()
        );
        self.session.send(&line).unwrap();
    }

    /// Runs `what`, waits for the script's `marker` and then for the prompt after it.
    ///
    /// Keys typed while the script still runs are its own, and the console may turn them
    /// into VT text for it; so the next line is typed once the prompt is back, as a user
    /// would.
    fn run_to_prompt(&mut self, what: &str, marker: &str) {
        self.run(what);
        self.session
            .expect(marker, Duration::from_secs(30))
            .unwrap_or_else(|e| panic!("the script's {what} did not print {marker}: {e}"));
        self.wait_for_prompt_after(marker);
    }

    fn wait_for_prompt_after(&mut self, marker: &str) {
        let at = self.session.output().rfind(marker).unwrap();
        let start = std::time::Instant::now();
        while !self
            .session
            .output()
            .get(at..)
            .is_some_and(|after| after.contains("PROMPT$"))
        {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no prompt after {marker}"
            );
            self.session.read_available().unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// The input mode the script's `input` action reports: a program sees the console's
    /// settings and the modes the line editor puts back for a command.
    fn input_mode(&mut self) -> String {
        self.run_to_prompt("input", "INPUT_MODE=0x");
        let output = self.session.output();
        let at = output.rfind("INPUT_MODE=0x").unwrap() + "INPUT_MODE=0x".len();
        output.get(at..at + 4).unwrap().to_owned()
    }

    /// What the screen shows, once output has stopped.
    fn screen(&mut self) -> String {
        self.session
            .settle(Duration::from_millis(500), Duration::from_secs(5))
            .unwrap();
        self.session.screen().text()
    }

    fn finish(mut self) {
        self.session.send("exit 0\r").unwrap();
        let code = self.session.wait().expect("process did not exit");
        assert_eq!(code, 0);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A program that leaves the console in a state the line editor cannot read is put right
/// before the next prompt (D68, decided with the user, 2026-09-29). `k3d cluster create`
/// left VT input on, and Enter and Backspace stopped working until the shell was closed.
#[test]
fn conpty_a_program_that_breaks_the_console_does_not_break_the_prompt() {
    let mut cash = ConsoleStateSession::start("break");
    cash.run_to_prompt("break", "BROKE_IT");

    // Enter must still end the line: without the repair it arrives as a bare `\r`, not
    // as the Enter key, and the line editor waits on.
    cash.session.send("echo SUM=$((40+2))\r").unwrap();
    cash.session
        .expect("SUM=42", Duration::from_secs(5))
        .expect("Enter did not reach the line editor after the console was broken");

    cash.run("report");
    cash.session
        .expect(
            "STATE vt_input=False vt_output=True no_auto_return=False cp=65001/65001",
            Duration::from_secs(30),
        )
        .expect("the console was not put back before the prompt");
    cash.finish();
}

/// A full-screen program that dies without leaving the alternate screen would have the
/// prompt drawn there, with everything before it out of sight (D68).
#[test]
fn conpty_a_program_that_dies_in_full_screen_leaves_the_prompt_on_the_main_screen() {
    let mut cash = ConsoleStateSession::start("alt");
    cash.session.send("echo MAIN_$((6*7))\r").unwrap();
    cash.session
        .expect("MAIN_42", Duration::from_secs(5))
        .unwrap();
    cash.run_to_prompt("alt", "LEFT_IN_FULL_SCREEN");
    cash.session.send("echo AFTER_$((6*7))\r").unwrap();
    cash.session
        .expect("AFTER_42", Duration::from_secs(5))
        .unwrap();

    let screen = cash.screen();
    assert!(
        screen.contains("MAIN_42") && !screen.contains("FULL_SCREEN_TEXT"),
        "the prompt stayed on the full-screen program's screen:\n{screen}"
    );
    cash.finish();
}

/// Leaving the alternate screen and resetting the scroll region move the cursor, and
/// after a healthy program neither may move the prompt (D68): a bare leave put the
/// output back into the line before it on a ConPTY.
#[test]
fn conpty_a_program_that_ran_leaves_a_healthy_prompt_where_it_was() {
    let mut cash = ConsoleStateSession::start("healthy");
    let mode = cash.input_mode();
    cash.session.send("echo HEALTHY_$((6*7))\r").unwrap();
    cash.session
        .expect("HEALTHY_42", Duration::from_secs(5))
        .unwrap();

    let screen = cash.screen();
    let lines: Vec<&str> = screen.lines().collect();
    let report = lines
        .iter()
        .position(|line| line.contains(&format!("INPUT_MODE=0x{mode}")))
        .unwrap_or_else(|| panic!("no report on the screen:\n{screen}"));
    assert_eq!(
        lines.get(report + 1..report + 3),
        Some(&["PROMPT$ echo HEALTHY_$((6*7))", "HEALTHY_42"][..]),
        "the prompt moved after the program:\n{screen}"
    );
    cash.finish();
}

/// A scroll region left behind confines everything after it to those rows, and output
/// above them is lost as it scrolls (D68).
#[test]
fn conpty_a_program_that_leaves_a_scroll_region_does_not_confine_later_output() {
    let mut cash = ConsoleStateSession::start("region");
    cash.run_to_prompt("region", "REGION_SET");
    let numbers: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
    cash.session
        .send(&format!(
            "for i in {}; do echo L$i; done\r",
            numbers.join(" ")
        ))
        .unwrap();
    cash.session.expect("L30", Duration::from_secs(5)).unwrap();

    // Rows 3 to 8 hold six lines; the whole screen holds the last twenty or so.
    let screen = cash.screen();
    assert!(
        screen.lines().any(|line| line == "L10") && screen.lines().any(|line| line == "L30"),
        "output after the program still scrolled in its region:\n{screen}"
    );
    cash.finish();
}

/// A program that takes the mouse turns quick edit off, and Windows Terminal then sends
/// the tab the mouse instead of selecting text. The prompt puts back the settings cash
/// started with (D68).
#[test]
fn conpty_a_program_that_took_the_mouse_gives_it_back() {
    let mut cash = ConsoleStateSession::start("mouse");
    let before = cash.input_mode();
    let took = cash.session.output().len();
    cash.run_to_prompt("mouse", "TOOK_THE_MOUSE");
    let after = cash.input_mode();
    assert_eq!(
        after, before,
        "the console's input settings were not put back"
    );

    // Where the console asks the terminal for the mouse, it must also let it go.
    let stream = cash.session.output().get(took..).unwrap_or_default();
    if let Some(asked) = stream.rfind("\x1b[?1003;1006h") {
        assert!(
            stream
                .rfind("\x1b[?1003;1006l")
                .is_some_and(|gave| gave > asked),
            "the terminal was left sending the mouse"
        );
    }
    cash.finish();
}

/// Keys typed ahead while a program had VT input on reach the console as VT text: the
/// line editor decodes them (crates/cash-crossterm/README.md, change 2), so the typed-ahead
/// command runs without a second Enter, and Backspace and the arrows edit it.
#[test]
fn conpty_a_program_that_had_vt_input_on_does_not_eat_keys_typed_ahead() {
    let mut cash = ConsoleStateSession::start("early");
    cash.run("early");
    cash.session
        .expect("TYPE_NOW", Duration::from_secs(30))
        .expect("the script did not turn VT input on");
    // X is rubbed out, and left then right leaves the cursor where it was.
    cash.session
        .send("echo EARLX\x7fY_\x1b[D\x1b[C$((1+1))\r")
        .unwrap();
    cash.session
        .expect("EARLY_2", Duration::from_secs(15))
        .expect("the command typed ahead did not run as typed");
    cash.finish();
}

// Keys that arrive after Enter belong to the command Enter starts. The line editor reads
/// the console in batches (crates/cash-crossterm/README.md), and a batch that ran past
/// Enter would keep the answer below from `read`, handing it to the next prompt instead.
#[test]
fn conpty_keys_after_enter_reach_the_command_it_runs() {
    let mut session = start_reedline_cash();
    // ConPTY does not send a trailing blank, so the prompt's space never arrives.
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    // One write, as a paste or a fast typist delivers it: the command, Enter, the answer.
    // The line after it waits in the console for the prompt `read` returns to.
    session.send("read -r answer\rTYPED_AHEAD\r").unwrap();
    session.send("echo \"GOT=[$answer]\"\r").unwrap();
    session
        .expect("GOT=[TYPED_AHEAD]", Duration::from_secs(10))
        .expect("read did not get the keys typed after its Enter");

    session.send("exit 0\r").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_vs_code_is_told_each_command_its_status_and_the_directory() {
    // VS Code, and the agents that run commands in its terminal (Copilot, Cline, Roo),
    // learn where a command starts and ends, what it was and how it ended from its OSC 633
    // marks, in the order its own bash script sends them: the shell is on Windows and
    // detects commands richly; the prompt between A and B, with the directory; then the
    // command line with the session's nonce, C before the output, D with the status.
    let mut session = ConPtySession::start(
        &PathBuf::from(CASH),
        &[
            "--noprofile",
            "--norc",
            "--no-config",
            "--disable-bracketed-paste",
            "--disable-color",
            "--input-backend=basic",
            "-i",
        ],
        Some(&[
            ("HISTFILE", ""),
            ("CASH_NO_OFFER", "1"),
            ("TERM_PROGRAM", "vscode"),
            ("VSCODE_NONCE", "n0nce"),
        ]),
    )
    .expect("failed to start cash.exe attached to Win32 ConPTY");

    session
        .expect("\x1b]633;B", Duration::from_secs(10))
        .expect("no prompt end mark");
    session.send_line("echo hi; (exit 3)").unwrap();
    session
        .expect("\x1b]633;D;3", Duration::from_secs(10))
        .expect("no command end mark with the status");
    let output = session.output().to_owned();
    let at = |needle: &str| {
        output
            .find(needle)
            .unwrap_or_else(|| panic!("no {needle:?} in {output:?}"))
    };
    let order = [
        at("\x1b]633;P;IsWindows=True"),
        at("\x1b]633;P;HasRichCommandDetection=True"),
        at("\x1b]633;A"),
        at("\x1b]633;P;Cwd="),
        at("\x1b]633;B"),
        at("\x1b]633;E;echo hi\\x3b (exit 3);n0nce"),
        at("\x1b]633;C"),
        at("\x1b]633;D;3"),
    ];
    assert!(
        order.is_sorted(),
        "marks out of order {order:?} in {output:?}"
    );
    assert!(
        output
            .get(order[6]..order[7])
            .is_some_and(|between| between.contains("hi")),
        "the output is not between C and D: {output:?}"
    );

    session.send_line("exit 0").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

#[test]
fn conpty_interactive_startup_and_prompt() {
    let mut session = start_interactive_cash();

    // The shell starts and prompts for input.
    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("did not see prompt in ConPTY");

    // Send a simple arithmetic expansion command.
    session.send_line("echo RESULT=$((20 + 22))").unwrap();
    session.expect("RESULT=42", Duration::from_secs(5)).unwrap();

    // Exit cleanly with status 0.
    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_interactive_variables_and_arithmetic() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    session
        .send_line("FOO=conpty_value; echo \"VAL=$FOO\"")
        .unwrap();
    session
        .expect("VAL=conpty_value", Duration::from_secs(5))
        .unwrap();

    session.send_line("exit 17").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 17);
}

#[test]
fn conpty_interactive_history_and_pipeline() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    // Execute multiple commands.
    session.send_line("echo cmd_one").unwrap();
    session.expect("cmd_one", Duration::from_secs(5)).unwrap();

    session.send_line("echo cmd_two").unwrap();
    session.expect("cmd_two", Duration::from_secs(5)).unwrap();

    // Run history builtin and expect numbered history table entries.
    session.send_line("history").unwrap();
    session
        .expect("1  echo cmd_one", Duration::from_secs(5))
        .unwrap();
    session
        .expect("2  echo cmd_two", Duration::from_secs(5))
        .unwrap();

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_interactive_multiline_block() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    // Multi-line loop.
    session
        .send_line("for x in alpha beta gamma; do echo \"ITEM:$x\"; done")
        .unwrap();
    session
        .expect("ITEM:alpha", Duration::from_secs(5))
        .unwrap();
    session.expect("ITEM:beta", Duration::from_secs(5)).unwrap();
    session
        .expect("ITEM:gamma", Duration::from_secs(5))
        .unwrap();

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_interactive_an_alias_runs_its_operators_and_applies_from_the_next_line() {
    // As in Bash at the prompt: an alias's `&&` is an operator, a pipe after it takes its
    // last command, and an alias defined on a line applies from the next line on.
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    session
        .send_line("alias both='echo ali_one && echo ali_two'")
        .unwrap();
    session.send_line("both | tr a-z A-Z").unwrap();
    session.expect("ALI_TWO", Duration::from_secs(5)).unwrap();
    session
        .send_line("alias same='echo SAME_ALIAS_RAN'; same; echo \"after:$?\"")
        .unwrap();
    session.expect("after:127", Duration::from_secs(5)).unwrap();
    session.send_line("same").unwrap();
    let (ran, screen) = session
        .wait_for_screen(
            |screen| {
                screen
                    .lines()
                    .any(|line| line.trim_end() == "SAME_ALIAS_RAN")
            },
            Duration::from_secs(5),
        )
        .unwrap();
    assert!(ran, "the alias did not run on the next line:\n{screen}");
    assert!(
        screen.lines().any(|line| line.trim_end() == "ali_one"),
        "the first command of the alias ran outside the pipe:\n{screen}"
    );

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_interactive_history_expansion_bang_dollar() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    // Run initial command with arguments.
    session.send_line("echo alpha beta_target").unwrap();
    session
        .expect("alpha beta_target", Duration::from_secs(5))
        .unwrap();

    // Verify !$ expands to last argument of previous command.
    session.send_line("echo EXP_DOLLAR=!$").unwrap();
    session
        .expect("echo EXP_DOLLAR=beta_target", Duration::from_secs(5))
        .unwrap();
    session
        .expect("EXP_DOLLAR=beta_target", Duration::from_secs(5))
        .unwrap();

    // Verify !^ expands to first argument of previous command (EXP_DOLLAR=beta_target).
    session.send_line("echo EXP_CARET=!^").unwrap();
    session
        .expect(
            "echo EXP_CARET=EXP_DOLLAR=beta_target",
            Duration::from_secs(5),
        )
        .unwrap();

    // Verify quick substitution ^old^new^.
    session.send_line("echo hello world").unwrap();
    session
        .expect("hello world", Duration::from_secs(5))
        .unwrap();
    session.send_line("^world^cash_user^").unwrap();
    session
        .expect("echo hello cash_user", Duration::from_secs(5))
        .unwrap();
    session
        .expect("hello cash_user", Duration::from_secs(5))
        .unwrap();

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_interactive_empty_history_bang_dollar() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    // When history is empty, typing `ls !$` must output event not found and NOT pass '!$' as a literal argument to ls.
    session.send_line("ls !$").unwrap();
    session
        .expect("cash: !$: event not found", Duration::from_secs(5))
        .unwrap();

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_read_e_edits_initial_text() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    // Send one Enter key. `send_line` writes CRLF, which ConPTY can expose as two
    // key events when the command switches the console into raw mode immediately.
    session
        .send(concat!(
            r#"read -e -p "EDIT> " -i ac value; echo "READ=[$value]""#,
            "\r"
        ))
        .unwrap();
    session
        .expect("EDIT> ac", Duration::from_secs(5))
        .expect("read did not display its prompt and initial text");

    // Move between 'a' and 'c', insert 'b', and submit the edited buffer.
    session.send("\x1b[Db\r").unwrap();
    session
        .expect("READ=[abc]", Duration::from_secs(5))
        .expect("read -e did not return the edited text");

    session
        .send(concat!(
            r#"read -e -p "EDIT2> " -i axbc value; echo "EDIT2=[$value]""#,
            "\r"
        ))
        .unwrap();
    session
        .expect("EDIT2> axbc", Duration::from_secs(5))
        .expect("second read did not start");

    // Home, Right, Delete, End, Backspace, then replace the final character.
    session.send("\x1b[H\x1b[C\x1b[3~\x1b[F\x7fc\r").unwrap();
    session
        .expect("EDIT2=[abc]", Duration::from_secs(5))
        .expect("read -e navigation and deletion produced the wrong text");

    session
        .send(concat!(
            r#"read -e -d : -p "DELIM> " value; echo "DELIM=[$value]""#,
            "\r"
        ))
        .unwrap();
    session
        .expect("DELIM> ", Duration::from_secs(5))
        .expect("delimiter read did not start");
    session.send("a\\:b:").unwrap();
    session
        .expect("DELIM=[a:b]", Duration::from_secs(5))
        .expect("read -e did not preserve an escaped custom delimiter");

    // Bash only uses -i when Readline was requested with -e or -E.
    session
        .send(concat!(
            r#"read -i seed -p "PLAIN> " value; echo "PLAIN=[$value]""#,
            "\r"
        ))
        .unwrap();
    session
        .expect("PLAIN> ", Duration::from_secs(5))
        .expect("plain read did not start");
    session.send("actual\r").unwrap();
    session
        .expect("PLAIN=[actual]", Duration::from_secs(5))
        .expect("read -i incorrectly applied initial text without -e or -E");

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_read_e_navigates_in_memory_history() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    session.send_line("history -s first-entry").unwrap();
    session.send_line("history -s second-entry").unwrap();
    session
        .send(concat!(
            r#"read -e -p "HIST> " value; echo "HISTORY=[$value]""#,
            "\r"
        ))
        .unwrap();
    session
        .expect("HIST> ", Duration::from_secs(5))
        .expect("read history prompt did not appear");

    // The command containing `read` is itself the newest history entry. Walk past it
    // to the two entries injected above, then forward once with Ctrl-N.
    session.send("\x10\x10\x10\x0e\r").unwrap();
    session
        .expect("HISTORY=[second-entry]", Duration::from_secs(5))
        .expect("read -e did not navigate the shell's in-memory history");

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

#[test]
fn conpty_read_capital_e_uses_shell_completion() {
    let mut session = start_interactive_cash();

    session
        .expect("cash", Duration::from_secs(5))
        .or_else(|_| session.expect("$", Duration::from_secs(2)))
        .expect("prompt displayed");

    session
        .send(concat!(
            r#"read -E -p "COMPLETE> " -i ech value; printf 'COMPLETED=[%s]\n' "$value""#,
            "\r"
        ))
        .unwrap();
    session
        .expect("COMPLETE> ech", Duration::from_secs(5))
        .expect("read completion prompt did not appear");
    session.send("\t\r").unwrap();
    session
        .expect("COMPLETED=[echo]", Duration::from_secs(5))
        .expect("read -E did not use the shell completion engine");

    session.send_line("exit 0").unwrap();
    let code = session.wait().expect("process did not exit");
    assert_eq!(code, 0);
}

/// Readline's `yank-last-arg`: Alt-. inserts the previous command's last word, and a second
/// press replaces it with the last word of the command before that.
#[test]
fn conpty_alt_dot_yanks_the_last_argument() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    session.send("true first OLDER_WORD\r").unwrap();
    session.send("true second NEWER_WORD\r").unwrap();

    // The output joins the words with `-`, which the typed line never contains.
    session.send("printf '%s-%s\\n' X \x1b.\r").unwrap();
    session
        .expect("X-NEWER_WORD", Duration::from_secs(10))
        .expect("Alt-. did not insert the last word of the previous command");

    // Now the printf is the previous command: the third press reaches the first `true`.
    session
        .send("printf '%s+%s\\n' Y \x1b.\x1b.\x1b.\r")
        .unwrap();
    session
        .expect("Y+OLDER_WORD", Duration::from_secs(10))
        .expect("repeated Alt-. did not walk back through history");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// A key binding in a vi keymap is refused, where it was dropped in silence: cash's vi mode
/// keeps its own keys.
#[test]
fn conpty_bind_in_a_vi_keymap_is_refused() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    session
        .send("bind -m vi-insert '\"\\C-x\": \"hi\"'; echo \"st=$?\"\r")
        .unwrap();
    session
        .expect("vi keymaps are not supported", Duration::from_secs(10))
        .expect("bind -m vi-insert did not say it is not supported");
    session
        .expect("st=1", Duration::from_secs(10))
        .expect("bind -m vi-insert did not fail");
    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// Alt-E opens croot below the line (D73): after `cd `, directories only; Enter picks the
/// selected one and the `cd` runs at once.
#[test]
fn conpty_alt_e_picks_a_directory_and_cd_runs() {
    let dir = tempfile::tempdir().unwrap();
    for directory in ["alpha_croot", "beta_croot"] {
        std::fs::create_dir(dir.path().join(directory)).unwrap();
    }
    std::fs::write(dir.path().join("file_croot.txt"), "").unwrap();
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    let place = cash_win32::path::render(dir.path());
    session.send(&format!("cd '{place}'\r")).unwrap();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt after cd");

    session.send("cd \x1be").unwrap();
    session
        .expect("[directories]", Duration::from_secs(10))
        .expect("the picker opened");
    session
        .expect("beta_croot/", Duration::from_secs(10))
        .expect("the picker lists the directories");
    // Down to beta, then Enter: the line becomes `cd beta_croot/` and runs.
    session.send("\x1b[B").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    session.send("\r").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    session.send("pwd | tr a-z A-Z\r").unwrap();
    session
        .expect("BETA_CROOT", Duration::from_secs(10))
        .expect("cd ran into the picked directory");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// `man` opens its browser on the alternate screen on Getting started; Down shows the
/// next topic at once, typing a name shows its page at once, and Esc, after clearing
/// the filter, goes back to the prompt as it was.
#[test]
fn conpty_man_shows_a_page_as_it_is_chosen_and_esc_leaves_it() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    session.send("man\r").unwrap();
    // 80 columns: the page alone.
    session
        .expect("READING THIS MANUAL", Duration::from_secs(10))
        .expect("the browser opened on Getting started");
    // Down: the next topic, at once.
    session.send("\x1b[B").unwrap();
    session
        .expect("THE SHORT VERSION", Duration::from_secs(10))
        .expect("Down showed the paths topic");
    // Typing a name: its page, at once, no Enter.
    session.send("sed").unwrap();
    session
        .expect("Edit text line by line", Duration::from_secs(10))
        .expect("sed's page shown as it was typed");
    session.send("\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    session.send("\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    session.send("echo back_from_man\r").unwrap();
    session
        .expect("back_from_man", Duration::from_secs(10))
        .expect("the prompt took commands again");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// After another command, croot lists files too, inserts a pick without running the
/// line, and stays open for the next until Esc (D73).
#[test]
fn conpty_alt_e_inserts_a_file_and_stays_open_for_other_commands() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("alpha_croot")).unwrap();
    std::fs::write(dir.path().join("file_croot.txt"), "").unwrap();
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    let place = cash_win32::path::render(dir.path());
    session.send(&format!("cd '{place}'\r")).unwrap();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt after cd");

    session.send("printf '%s+\\n' \x1be").unwrap();
    session
        .expect("[all]", Duration::from_secs(10))
        .expect("the picker opened with files");
    session
        .expect("file_croot.txt", Duration::from_secs(10))
        .expect("the picker lists the file");
    // The file is the last entry; Enter inserts it and the picker stays open.
    session.send("\x1b[F").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    session.send("\r").unwrap();
    session
        .expect("1 picked", Duration::from_secs(10))
        .expect("the picker stayed open after the pick");
    // A second pick, the directory at the top: the line shows both while the picker is open.
    session.send("\x1b[H").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    session.send("\r").unwrap();
    session
        .expect("file_croot.txt alpha_croot/", Duration::from_secs(10))
        .expect("the picks showed on the command line while picking");
    session.send("\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    // The line, now `printf '%s+\n' file_croot.txt alpha_croot/ `, runs on Enter.
    session.send("\r").unwrap();
    session
        .expect("file_croot.txt+", Duration::from_secs(10))
        .expect("the pick was inserted as an argument");
    session
        .expect("alpha_croot/+", Duration::from_secs(10))
        .expect("the second pick was inserted too");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// An interactive reedline cash that keeps its records in `local`, as its
/// `%LOCALAPPDATA%`, rather than nowhere.
fn start_cash_keeping_records(local: &Path) -> ConPtySession {
    let temp = std::env::temp_dir();
    let temp = temp.to_string_lossy();
    let local = local.to_string_lossy();
    ConPtySession::start(
        &PathBuf::from(CASH),
        &[
            "--noprofile",
            "--norc",
            "--no-config",
            "--disable-color",
            "--input-backend=reedline",
            "-i",
        ],
        Some(&[
            ("HISTFILE", ""),
            ("PS1", "PROMPT$ "),
            ("CASH_NO_OFFER", "1"),
            ("TEMP", &temp),
            ("LOCALAPPDATA", &local),
        ]),
    )
    .expect("failed to start cash.exe attached to Win32 ConPTY")
}

/// Waits for `session` to go quiet for 400 ms, at most 5 s.
fn settle(session: &mut ConPtySession) {
    session
        .settle(Duration::from_millis(400), Duration::from_secs(5))
        .unwrap();
}

/// Waits up to 10 s for `text` to have come at least `times` times in the session's output,
/// and fails the test if it has not: a count taken just after [`settle`] can come before a
/// shell on a busy machine has answered, since a pause of 400 ms is no proof that it has.
fn expect_count(session: &mut ConPtySession, text: &str, times: usize) {
    let start = std::time::Instant::now();
    loop {
        session.read_available().unwrap();
        let seen = session.output().matches(text).count();
        if seen >= times {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "`{text}` came {seen} times, not {times}:\n{}",
            session.output()
        );
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Ctrl-R opens the history below the line (D79): typing filters it, Enter puts the
/// command picked on the line and Tab runs it at once; Ctrl-R in the picker shows what ran
/// in this directory, from the record kept in `%LOCALAPPDATA%\cash`.
#[test]
fn conpty_ctrl_r_picks_from_the_history() {
    let local = tempfile::tempdir().unwrap();
    let here = tempfile::tempdir().unwrap();
    let mut session = start_cash_keeping_records(local.path());
    let count = |session: &ConPtySession, text: &str| session.output().matches(text).count();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    // Two commands in the start directory, one in another, then one more in the start directory.
    let start = std::env::current_dir().unwrap();
    let start = cash_win32::path::render(&start);
    let place = cash_win32::path::render(here.path());
    for line in [
        "echo alpha_hist | tr a-z A-Z".to_owned(),
        "echo beta_hist | tr a-z A-Z".to_owned(),
        format!("cd '{place}'"),
        "echo gamma_hist | tr a-z A-Z".to_owned(),
        format!("cd '{start}'"),
        "echo delta_hist | tr a-z A-Z".to_owned(),
    ] {
        session.send(&format!("{line}\r")).unwrap();
        settle(&mut session);
    }
    expect_count(&mut session, "BETA_HIST", 1);

    // Ctrl-R, `beta`, Enter: the command is on the line; Enter runs it.
    session.send("\x12").unwrap();
    session
        .expect("Enter edit  Tab run", Duration::from_secs(10))
        .expect("the picker opened");
    session.send("beta").unwrap();
    settle(&mut session);
    session.send("\r").unwrap();
    settle(&mut session);
    assert_eq!(
        count(&session, "BETA_HIST"),
        1,
        "Enter ran the command at once"
    );
    session.send("\r").unwrap();
    settle(&mut session);
    expect_count(&mut session, "BETA_HIST", 2);

    // Tab runs it at once.
    session.send("\x12alpha").unwrap();
    settle(&mut session);
    session.send("\t").unwrap();
    settle(&mut session);
    expect_count(&mut session, "ALPHA_HIST", 2);

    // In the other directory, Ctrl-R twice: what ran there only. `echo` there is gamma's,
    // where the whole history's newest `echo` is the one just run.
    session.send(&format!("cd '{place}'\r")).unwrap();
    settle(&mut session);
    session.send("\x12").unwrap();
    settle(&mut session);
    session.send("\x12").unwrap();
    session
        .expect("History in", Duration::from_secs(10))
        .expect("the picker switched to this directory");
    session.send("echo").unwrap();
    settle(&mut session);
    session.send("\r").unwrap();
    settle(&mut session);
    session.send("\r").unwrap();
    settle(&mut session);
    expect_count(&mut session, "GAMMA_HIST", 2);

    // What `history -c` took out is gone from this directory's list too, though the record
    // still holds it.
    session.send("history -c\r").unwrap();
    settle(&mut session);
    session.send("\x12").unwrap();
    settle(&mut session);
    session.send("\x12").unwrap();
    let (empty, screen) = session
        .wait_for_screen(
            |screen| {
                screen
                    .lines()
                    .any(|row| row.starts_with("History in") && row.contains("   0   "))
            },
            Duration::from_secs(10),
        )
        .unwrap();
    assert!(empty, "this directory's list is not empty:\n{screen}");
    session.send("\x1b").unwrap();
    settle(&mut session);

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);

    // The record holds each command with the directory it ran in.
    let ran = std::fs::read_to_string(local.path().join("cash").join("history-directories"))
        .expect("the directories of the commands were kept");
    let directory_of = |needle: &str| {
        ran.lines()
            .find(|line| line.contains(needle))
            .and_then(|line| line.split('\t').nth(1))
            .unwrap_or_default()
            .to_lowercase()
    };
    assert_eq!(directory_of("gamma_hist"), place.to_lowercase(), "{ran}");
    assert_eq!(directory_of("delta_hist"), start.to_lowercase(), "{ran}");
}

/// The directories an interactive cash goes to are recorded (D80), and the next cash jumps to
/// them: `z WORD`, `z -i` and its list, Tab after `z`, and Alt-E's Alt-H.
#[test]
fn conpty_z_jumps_to_directories_a_session_before_went_to() {
    let local = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let one = root.path().join("zeta_one");
    let deep = root.path().join("zeta_two").join("deep");
    let three = root.path().join("zeta_three");
    for directory in [&one, &deep, &three] {
        std::fs::create_dir_all(directory).unwrap();
    }
    let [one, deep, three] = [&one, &deep, &three].map(|path| cash_win32::path::render(path));

    // The first session goes to all three; the second never goes to `zeta_three`.
    let mut first = start_cash_keeping_records(local.path());
    first
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    for directory in [&one, &three, &deep] {
        first.send(&format!("cd '{directory}'\r")).unwrap();
        settle(&mut first);
    }
    first.send("exit 0\r").unwrap();
    assert_eq!(first.wait().expect("process did not exit"), 0);

    let mut session = start_cash_keeping_records(local.path());
    let count = |session: &ConPtySession, text: &str| session.output().matches(text).count();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    session.send("z deep && pwd\r").unwrap();
    settle(&mut session);
    expect_count(&mut session, &deep, 1);

    // `z -i`: a list of the matches; Enter goes to the one picked, `zeta_one`, as good as
    // `zeta_three` and recorded first.
    session.send("z -i zeta\r").unwrap();
    session
        .expect("Enter go", Duration::from_secs(10))
        .expect("the list opened");
    session.send("\r").unwrap();
    settle(&mut session);
    // The list may show the directory whole (where `TEMP` is not under the home directory as
    // spelled, as on CI's `RUNNER~1`), so count what `pwd` adds.
    let listed = count(&session, &one);
    session.send("pwd\r").unwrap();
    settle(&mut session);
    expect_count(&mut session, &one, listed + 1);

    // Tab puts the directory on the line.
    session.send("z dee\t").unwrap();
    settle(&mut session);
    session.send("\r").unwrap();
    settle(&mut session);
    session.send("pwd\r").unwrap();
    settle(&mut session);
    expect_count(&mut session, &deep, 3);

    // Alt-E's Alt-H: the recorded directories, though this session has been in few.
    session.send("\x0c").unwrap();
    settle(&mut session);
    session.send("\x1be").unwrap();
    session
        .expect("Alt-H", Duration::from_secs(10))
        .expect("the picker opened");
    session.send("\x1bh").unwrap();
    let (shown, screen) = session
        .wait_for_screen(
            |screen| screen.contains("zeta_three/"),
            Duration::from_secs(10),
        )
        .unwrap();
    assert!(shown, "{screen}");
    session.send("\x1b").unwrap();
    settle(&mut session);

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// `set -o vi` edits the next line with vi keys: Esc leaves insert mode, `x` deletes the
/// character under the cursor, and Enter runs the line from normal mode.
#[test]
fn conpty_set_o_vi_edits_with_vi_keys() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    session.send("set -o vi\r").unwrap();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt after set -o vi");
    // Esc puts the cursor on the `X`, which `x` deletes; the output joins the words with
    // `-`, which the typed line never contains.
    session.send("printf '%s-%s\\n' A BX\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    session.send("x\r").unwrap();
    session
        .expect("A-B", Duration::from_secs(10))
        .expect("Esc then x did not delete the last character");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// Readline's `edit-and-execute-command`: Ctrl-X Ctrl-E opens the line in `$VISUAL` and
/// runs what the editor saves. The "editor" here is cash's `sed -i`.
#[test]
fn conpty_ctrl_x_ctrl_e_runs_the_edited_line() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    session
        .send("export VISUAL='sed -i s/ORIGINAL/EDITED/'\r")
        .unwrap();
    session.send("echo ORIGINAL$((20 + 3))\x18\x05").unwrap();
    session
        .expect("EDITED23", Duration::from_secs(10))
        .expect("Ctrl-X Ctrl-E did not run the edited line");

    // History holds the line as typed and as edited, as Bash's does, and not the `fc`.
    session
        .send("history 3 | sed 's/^ *[0-9]* *//; s/ /_/g'\r")
        .unwrap();
    session
        .expect("echo_EDITED$((20_+_3))", Duration::from_secs(10))
        .expect("the edited line was not recorded in history");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// fish's abbreviations (D60): the command word expands on Space and on Enter, history
/// keeps the expansion, and an erased abbreviation expands no more.
#[test]
fn conpty_abbr_expands_as_the_command_word() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    // Quoted whole, so the expansion keeps its own quotes.
    session.send("abbr -a pj \"printf '%s-%s\\n'\"\r").unwrap();

    // Each check looks for output that no typed line contains, so it holds however the
    // terminal happens to draw the lines around it.

    // On Space: the typed line becomes `printf '%s-%s\n' A B`. The keys go in one write,
    // so they are read together.
    session.send("pj A B\r").unwrap();
    session
        .expect("A-B", Duration::from_secs(10))
        .expect("the abbreviation did not expand on Space");

    // Not as an argument: printed as it was typed, in brackets.
    session.send("printf '<%s>\\n' pj\r").unwrap();
    session
        .expect("<pj>", Duration::from_secs(10))
        .expect("an argument expanded");

    // On Enter, with nothing after it.
    session
        .send("abbr -a pk \"printf 'K%s%s\\n' x y\"\r")
        .unwrap();
    session.send("pk\r").unwrap();
    session
        .expect("Kxy", Duration::from_secs(10))
        .expect("the abbreviation did not expand on Enter");

    // The session has no PATH, so cash's own awk: history lines whose command is the
    // expanded `printf 'K…`.
    session
        .send("history 5 | awk '$2 == \"printf\" && /K%s/ {n++} END {print \"HIST=\" n}'\r")
        .unwrap();
    session
        .expect("HIST=1", Duration::from_secs(10))
        .expect("history did not keep the expansion");

    session.send("abbr -e pj\r").unwrap();
    session.send("pj D E\r").unwrap();
    session
        .expect("pj: command not found", Duration::from_secs(10))
        .expect("an erased abbreviation still expanded");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// The collapsing prompt (D61): with `CASH_TRANSIENT_PS1` set, an entered line keeps that
/// prompt, expanded like PS1, instead of the full one; unset, prompts stay as they were.
#[test]
fn conpty_transient_prompt_replaces_an_entered_lines_prompt() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    session.send("CASH_TRANSIENT_PS1='\\s> '\r").unwrap();
    session.send("echo COLLAPSED_$((6 * 7))\r").unwrap();
    session
        .expect("COLLAPSED_42", Duration::from_secs(10))
        .expect("command did not run");
    session.send("unset CASH_TRANSIENT_PS1\r").unwrap();
    session.send("echo FULL_$((6 * 8))\r").unwrap();
    session
        .expect("FULL_48", Duration::from_secs(10))
        .expect("command did not run");
    session
        .settle(Duration::from_millis(300), Duration::from_secs(5))
        .unwrap();

    let screen = session.screen().text();
    let line_of = |needle: &str| {
        screen
            .lines()
            .find(|line| line.contains(needle))
            .unwrap_or_default()
            .trim_end()
            .to_owned()
    };
    // The line that set it was entered at the full prompt; the next one collapses. The
    // escape is `\s`, the shell's name: `\$` is `#` for an administrator, as CI runs.
    assert_eq!(
        line_of("CASH_TRANSIENT_PS1="),
        "PROMPT$ CASH_TRANSIENT_PS1='\\s> '",
        "{screen}"
    );
    assert_eq!(
        line_of("echo COLLAPSED"),
        "cash> echo COLLAPSED_$((6 * 7))",
        "{screen}"
    );
    assert_eq!(
        line_of("echo FULL"),
        "PROMPT$ echo FULL_$((6 * 8))",
        "{screen}"
    );

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// Keys typed right after a `bind -x` key, read in the same batch, reach the next prompt;
/// the line editor dropped them (crates/cash-reedline/README.md, change 5).
#[test]
fn conpty_keys_after_a_bound_key_reach_the_next_prompt() {
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    session.send("bind -x '\"\\C-t\": true'\r").unwrap();
    session
        .settle(Duration::from_millis(300), Duration::from_secs(5))
        .unwrap();

    // One write: the bound key, then a whole command typed ahead.
    session.send("\x14echo TYPED_AHEAD_$((2 + 2))\r").unwrap();
    session
        .expect("TYPED_AHEAD_4", Duration::from_secs(10))
        .expect("keys typed after a bound key were lost");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// fish's directory history on the keys (D62): Alt-← and Alt-→ on an empty line go back and
/// forward through the directories visited; on a line with text they move a word.
#[test]
fn conpty_alt_arrows_walk_the_directory_history() {
    const ALT_LEFT: &str = "\x1b[1;3D";
    const ALT_RIGHT: &str = "\x1b[1;3C";

    let root = tempfile::tempdir().unwrap();
    for name in ["first_dir", "second_dir"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    let root = root.path().to_string_lossy().replace('\\', "/");
    session
        .send(&format!("cd '{root}/first_dir'; cd ../second_dir\r"))
        .unwrap();
    session
        .send("here() { echo \"AT=${PWD##*/}\"; }\r")
        .unwrap();

    session.send(ALT_LEFT).unwrap();
    session.send("here\r").unwrap();
    session
        .expect("AT=first_dir", Duration::from_secs(10))
        .expect("Alt-Left on an empty line did not go back");

    session.send(ALT_RIGHT).unwrap();
    session.send("here\r").unwrap();
    session
        .expect("AT=second_dir", Duration::from_secs(10))
        .expect("Alt-Right on an empty line did not go forward");

    // With text on the line, Alt-Left moves to the start of the last word.
    session.send("echo abc def").unwrap();
    session.send(ALT_LEFT).unwrap();
    session.send("Z\r").unwrap();
    session
        .expect("abc Zdef", Duration::from_secs(10))
        .expect("Alt-Left on a line with text did not move a word");
    // A marker of its own: `AT=second_dir` is on the screen already.
    session.send("echo \"STILL=${PWD##*/}\"\r").unwrap();
    session
        .expect("STILL=second_dir", Duration::from_secs(10))
        .expect("Alt-Left on a line with text changed directory");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

/// The first Tab inserts what the directories share, and the second opens the completion menu
/// on the directory the history hint leads to, so Enter takes that one rather than the first
/// (D40; crates/cash-reedline/README.md, changes 6 and 7).
#[test]
fn conpty_tab_over_a_history_hint_opens_the_menu_on_its_directory() {
    let root = tempfile::tempdir().unwrap();
    for name in ["docker-fullstack-lab", "docker-labs", "dockersub"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    let mut session = start_reedline_cash();
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");

    let root = root.path().to_string_lossy().replace('\\', "/");
    session
        .send(&format!("cd '{root}'; history -s 'cd docker-labs/'\r"))
        .unwrap();
    let quiet = |session: &mut ConPtySession| {
        session
            .settle(Duration::from_millis(300), Duration::from_secs(5))
            .unwrap();
    };
    quiet(&mut session);

    // The hint after `cd dock` is `er-labs/`. The first Tab inserts the shared `er`, the
    // second opens the menu; the first Enter takes the directory selected there, the second
    // runs the line.
    session.send("cd dock\t").unwrap();
    quiet(&mut session);
    session.send("\t").unwrap();
    quiet(&mut session);
    session.send("\r").unwrap();
    quiet(&mut session);
    session.send("\r").unwrap();
    session.send("echo \"AT=${PWD##*/}\"\r").unwrap();
    session
        .expect("AT=docker-labs", Duration::from_secs(10))
        .expect("Tab over the hint did not open the menu on the hinted directory");

    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

// ---- Ctrl-Z and `kill -STOP` (D19) ----
//
// Windows has no Ctrl-Z signal: the key is a record with the character 0x1A in the console's
// input queue. cash takes one that no program reads and stops the foreground job with its
// tree; a program that reads the keyboard keeps it. `ping.exe` never reads the keyboard
// and prints a reply a second, so whether it runs shows in the output.

/// What each of ping's replies contains, in any language Windows speaks.
const REPLY: &str = "127.0.0.1: ";

/// A reedline cash on a ConPTY whose commands can find `ping.exe`, `cmd` and `sort`.
fn start_job_cash() -> ConPtySession {
    let system_root = cash_win32::fs::windows_directory()
        .to_string_lossy()
        .into_owned();
    let temp = std::env::temp_dir();
    let temp = temp.to_string_lossy();
    let path = std::env::var("PATH").unwrap_or_default();
    let mut session = ConPtySession::start(
        &PathBuf::from(CASH),
        &[
            "--noprofile",
            "--norc",
            "--no-config",
            "--disable-color",
            "--input-backend=reedline",
            "-i",
        ],
        Some(&[
            ("HISTFILE", ""),
            ("PS1", "PROMPT$ "),
            ("CASH_NO_OFFER", "1"),
            ("TEMP", &temp),
            ("TMP", &temp),
            ("SystemRoot", &system_root),
            ("PATH", &path),
        ]),
    )
    .expect("failed to start cash.exe attached to Win32 ConPTY");
    session
        .expect("PROMPT$", Duration::from_secs(10))
        .expect("prompt displayed");
    session
}

/// Reads whatever arrives for `period`.
fn read_for(session: &mut ConPtySession, period: Duration) {
    let start = std::time::Instant::now();
    while start.elapsed() < period {
        session.read_available().unwrap();
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// The output after byte `from`, an earlier length of it.
fn since(session: &ConPtySession, from: usize) -> &str {
    session.output().get(from..).unwrap_or_default()
}

/// Waits for `needle` in the output after byte `from`.
fn expect_after(session: &mut ConPtySession, from: usize, needle: &str, timeout: Duration) {
    let start = std::time::Instant::now();
    while !since(session, from).contains(needle) {
        assert!(
            start.elapsed() < timeout,
            "no {needle:?} within {timeout:?}; output since:\n{}",
            since(session, from)
        );
        session.read_available().unwrap();
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// How many of ping's replies arrived after byte `from`.
fn replies_since(session: &ConPtySession, from: usize) -> usize {
    since(session, from).matches(REPLY).count()
}

/// Waits a little over two replies' time and checks that none came: the job is suspended.
fn assert_suspended(session: &mut ConPtySession, what: &str) {
    let from = session.output().len();
    read_for(session, Duration::from_millis(2500));
    assert_eq!(
        replies_since(session, from),
        0,
        "{what}: ping went on replying; output since:\n{}",
        since(session, from)
    );
}

fn finish(mut session: ConPtySession) {
    session.send("exit 0\r").unwrap();
    assert_eq!(session.wait().expect("process did not exit"), 0);
}

#[test]
fn conpty_ctrl_z_stops_a_foreground_program_and_fg_resumes_it() {
    let mut session = start_job_cash();
    session.send("ping.exe -n 6 127.0.0.1\r").unwrap();
    session.expect(REPLY, Duration::from_secs(10)).unwrap();

    let at_ctrl_z = session.output().len();
    session.send("\x1a").unwrap();
    expect_after(&mut session, at_ctrl_z, "Stopped", Duration::from_secs(5));
    assert!(since(&session, at_ctrl_z).contains("^Z"), "no ^Z shown");
    assert_suspended(&mut session, "after Ctrl-Z");

    let mark = session.output().len();
    session.send("echo \"STATUS=[$?]\"; jobs\r").unwrap();
    expect_after(&mut session, mark, "STATUS=[148]", Duration::from_secs(5));
    expect_after(&mut session, mark, "Stopped", Duration::from_secs(5));

    let mark = session.output().len();
    session.send("fg; echo \"FG=[$?]\"\r").unwrap();
    expect_after(&mut session, mark, REPLY, Duration::from_secs(5));
    expect_after(&mut session, mark, "FG=[0]", Duration::from_secs(15));

    let mark = session.output().len();
    session.send("echo \"JOBS=[$(jobs)]\"\r").unwrap();
    expect_after(&mut session, mark, "JOBS=[]", Duration::from_secs(5));
    finish(session);
}

/// To a program reading the keyboard, Ctrl-Z then Enter ends the input, as Ctrl-D does on
/// Unix; cash leaves it that key, however long it waits.
#[test]
fn conpty_ctrl_z_stays_end_of_input_for_a_program_reading_the_keyboard() {
    let mut session = start_job_cash();
    session.send("sort\r").unwrap();
    read_for(&mut session, Duration::from_millis(1000));

    let mark = session.output().len();
    session.send("banana\rapple\r").unwrap();
    read_for(&mut session, Duration::from_millis(300));
    session.send("\x1a").unwrap();
    // Well past the time after which cash takes a Ctrl-Z no program reads.
    read_for(&mut session, Duration::from_millis(800));
    session.send("\r").unwrap();
    expect_after(
        &mut session,
        mark,
        "apple\r\nbanana",
        Duration::from_secs(10),
    );
    assert!(
        !since(&session, mark).contains("Stopped"),
        "sort was stopped rather than given its end of input"
    );

    let mark = session.output().len();
    session.send("echo \"JOBS=[$(jobs)]\"\r").unwrap();
    expect_after(&mut session, mark, "JOBS=[]", Duration::from_secs(5));
    finish(session);
}

/// Only the Ctrl-Z is taken from the console: keys typed before it wait for the prompt.
#[test]
fn conpty_keys_typed_before_ctrl_z_reach_the_prompt() {
    let mut session = start_job_cash();
    session.send("ping.exe -n 6 127.0.0.1\r").unwrap();
    session.expect(REPLY, Duration::from_secs(10)).unwrap();

    let mark = session.output().len();
    session.send("echo TYPED_$((40 + 2))").unwrap();
    session.send("\x1a").unwrap();
    expect_after(&mut session, mark, "Stopped", Duration::from_secs(5));
    session.send("\r").unwrap();
    expect_after(&mut session, mark, "TYPED_42", Duration::from_secs(5));

    session.send("kill -KILL %1\r").unwrap();
    finish(session);
}

/// `kill -STOP %1` stops the job's whole tree, as D19 and D22 have it: here `cmd` and the
/// `ping` it runs, which went on replying when only `cmd` was suspended.
#[test]
fn conpty_kill_stop_stops_a_background_jobs_whole_tree() {
    let mut session = start_job_cash();
    session.send("cmd /c ping.exe -n 15 127.0.0.1 &\r").unwrap();
    session.expect(REPLY, Duration::from_secs(10)).unwrap();

    session.send("kill -STOP %1\r").unwrap();
    read_for(&mut session, Duration::from_millis(700));
    assert_suspended(&mut session, "after kill -STOP %1");
    let mark = session.output().len();
    session.send("jobs\r").unwrap();
    expect_after(&mut session, mark, "Stopped", Duration::from_secs(5));

    let mark = session.output().len();
    session.send("kill -CONT %1\r").unwrap();
    expect_after(&mut session, mark, REPLY, Duration::from_secs(5));
    let mark = session.output().len();
    session.send("jobs\r").unwrap();
    expect_after(&mut session, mark, "Running", Duration::from_secs(5));

    session.send("kill -KILL %1\r").unwrap();
    finish(session);
}

/// A job started with `&` and brought back with `fg` stops on Ctrl-Z, and `bg` resumes it.
#[test]
fn conpty_ctrl_z_stops_a_job_brought_to_the_foreground() {
    let mut session = start_job_cash();
    session.send("ping.exe -n 15 127.0.0.1 &\r").unwrap();
    session.expect(REPLY, Duration::from_secs(10)).unwrap();

    let mark = session.output().len();
    session.send("fg\r").unwrap();
    expect_after(&mut session, mark, REPLY, Duration::from_secs(5));
    session.send("\x1a").unwrap();
    expect_after(&mut session, mark, "Stopped", Duration::from_secs(5));
    assert_suspended(&mut session, "after Ctrl-Z under fg");

    let mark = session.output().len();
    session.send("bg\r").unwrap();
    expect_after(&mut session, mark, REPLY, Duration::from_secs(5));

    session.send("kill -KILL %1\r").unwrap();
    finish(session);
}

/// A program stopped with Ctrl-Z becomes a job's, and its process is held open as a
/// background job's is (spec D22): once it has ended, its pid still names it, so Windows
/// cannot hand the number to another program while cash may be asked about it.
#[test]
fn conpty_ctrl_z_holds_the_stopped_programs_pid_after_it_ends() {
    use cash_win32::process::{is_pid_alive, now_filetime, started};

    let before = now_filetime();
    let mut session = start_job_cash();
    session.send("ping.exe -n 3 127.0.0.1\r").unwrap();
    session.expect(REPLY, Duration::from_secs(10)).unwrap();
    let at_ctrl_z = session.output().len();
    session.send("\x1a").unwrap();
    expect_after(&mut session, at_ctrl_z, "Stopped", Duration::from_secs(5));

    // `PI""D` as typed, so that `PID=[` is only ever the output.
    let mark = session.output().len();
    session.send("echo \"PI\"\"D=[$(jobs -p)]\"\r").unwrap();
    expect_after(&mut session, mark, "PID=[", Duration::from_secs(5));
    let start = std::time::Instant::now();
    let pid: u32 = loop {
        let shown = since(&session, mark);
        let pid = shown
            .rsplit("PID=[")
            .next()
            .filter(|rest| rest.contains(']'))
            .and_then(|rest| rest.split(']').next())
            .and_then(|pid| pid.trim().parse().ok());
        if let Some(pid) = pid {
            break pid;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "no pid in: {shown}"
        );
        session.read_available().unwrap();
        std::thread::sleep(Duration::from_millis(15));
    };

    let mark = session.output().len();
    session.send("fg; echo \"FG=[$?]\"\r").unwrap();
    expect_after(&mut session, mark, "FG=[0]", Duration::from_secs(15));

    // The job has left the table, and with it the job's own handle on the process; the
    // next program started lets go of the job object's (`jobreg::sweep`).
    let mark = session.output().len();
    session
        .send("echo \"JOBS=[$(jobs)]\"; cmd.exe /d /c exit 0\r")
        .unwrap();
    expect_after(&mut session, mark, "JOBS=[]", Duration::from_secs(5));
    let mark = session.output().len();
    session.send("echo \"SWEPT=[$?]\"\r").unwrap();
    expect_after(&mut session, mark, "SWEPT=[0]", Duration::from_secs(5));

    // The program has ended, and nothing but cash's hold keeps its process.
    let began = started(pid);
    let after = now_filetime();
    assert!(
        began.is_some_and(|at| before <= at && at <= after),
        "pid {pid} no longer names the stopped program: started {began:?}, \
         test ran {before}..{after}"
    );
    assert!(!is_pid_alive(pid), "pid {pid} names a running process");
    finish(session);
}
