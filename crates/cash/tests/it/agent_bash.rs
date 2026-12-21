//! `cash --agent-bash`: `agent\bash.exe` beside `cash.exe`, a hard link to it. Claude Code
//! takes the Bash `CLAUDE_CODE_GIT_BASH_PATH` names only when its file is called
//! `bash.exe`.
#![allow(
    clippy::tests_outside_test_module,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction, and a failed \
              assumption in a test should abort it loudly"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::common::CASH;

/// A directory of the test's own with a copy of the test's `cash.exe` in it, so that the
/// link is to the copy; the copy.
fn copy_of_cash(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("agent-bash")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let exe = dir.join("cash.exe");
    std::fs::copy(CASH, &exe).unwrap();
    exe
}

/// `exe ARGS`, with a home of the test's own: a login shell reads no profile of whoever
/// runs the tests.
fn run(exe: &Path, args: &[&str]) -> Output {
    let home = exe.parent().unwrap().join("home");
    Command::new(exe)
        .args(args)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CASH_NO_OFFER", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn agent_bash_is_cash_by_the_name_claude_code_takes() {
    let exe = copy_of_cash("make");
    let link = exe.parent().unwrap().join("agent").join("bash.exe");

    let made = run(&exe, &["--agent-bash"]);
    let stdout = text(&made.stdout);
    assert!(made.status.success(), "{}", text(&made.stderr));
    assert!(stdout.contains(r"\agent\bash.exe made, a link"), "{stdout}");
    // The line for Claude Code's settings, its backslashes doubled for JSON.
    assert!(
        stdout.contains(r#""env": { "CLAUDE_CODE_GIT_BASH_PATH": ""#)
            && stdout.contains(r#"\\agent\\bash.exe" }"#),
        "{stdout}"
    );
    assert!(cash_win32::fs::same_file(&link, &exe));

    let again = run(&exe, &["--agent-bash"]);
    assert!(
        text(&again.stdout).contains("is this cash already"),
        "{}",
        text(&again.stdout)
    );

    // Started as `bash.exe`, as Claude Code starts it, it is the shell in Bash's mode, not
    // POSIX mode, a login shell reading no profile here.
    let shell = run(
        &link,
        &[
            "-c",
            "-l",
            "shopt -qo posix && echo posix || echo bash; echo \"${BASH_VERSINFO[0]}\"",
        ],
    );
    assert_eq!(text(&shell.stdout), "bash\n5\n", "{}", text(&shell.stderr));

    // A link to an older cash.exe, as a build in place leaves one, is made again.
    std::fs::remove_file(&link).unwrap();
    std::fs::write(&link, b"an older cash").unwrap();
    let remade = run(&exe, &["--agent-bash"]);
    assert!(
        text(&remade.stdout).contains("made, a link"),
        "{}",
        text(&remade.stderr)
    );
    assert!(cash_win32::fs::same_file(&link, &exe));

    let wrong = run(&exe, &["--agent-bash", "D:/elsewhere"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(
        text(&wrong.stderr).contains("usage: cash --agent-bash"),
        "{}",
        text(&wrong.stderr)
    );

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}
