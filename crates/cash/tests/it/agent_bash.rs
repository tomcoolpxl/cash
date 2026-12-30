//! `cash --agent-bash`: `agent\bash.exe` and `agent\sh.exe` beside `cash.exe`, hard links to
//! it. Claude Code takes the Bash `CLAUDE_CODE_GIT_BASH_PATH` names only when its file is
//! called `bash.exe`, and a program started from cash finds both, their directory being
//! first on `PATH` there.
#![allow(
    clippy::tests_outside_test_module,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction, and a failed \
              assumption in a test should abort it loudly"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::common::{CASH, doctor_finding, isolate, output_of, system32, unix_spelling};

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
    let sh = link.with_file_name("sh.exe");

    let made = run(&exe, &["--agent-bash"]);
    let stdout = text(&made.stdout);
    assert!(made.status.success(), "{}", text(&made.stderr));
    assert!(
        stdout.contains(r"\agent\bash.exe and sh.exe made, links to this cash"),
        "{stdout}"
    );
    // The line for Claude Code's settings, its backslashes doubled for JSON.
    assert!(
        stdout.contains(r#""env": { "CLAUDE_CODE_GIT_BASH_PATH": ""#)
            && stdout.contains(r#"\\agent\\bash.exe" }"#),
        "{stdout}"
    );
    assert!(cash_win32::fs::same_file(&link, &exe));
    assert!(cash_win32::fs::same_file(&sh, &exe));

    let again = run(&exe, &["--agent-bash"]);
    assert!(
        text(&again.stdout).contains("are this cash already"),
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
    let posix = run(&sh, &["-c", "shopt -qo posix && echo posix || echo bash"]);
    assert_eq!(text(&posix.stdout), "posix\n", "{}", text(&posix.stderr));

    // Run as one of its links, it finds the links it has, and makes no `agent\agent`.
    let by_link = run(&link, &["--agent-bash"]);
    assert!(
        text(&by_link.stdout).contains("are this cash already"),
        "{}",
        text(&by_link.stdout)
    );
    assert!(!link.with_file_name("agent").exists());

    // With `bash.exe` alone, as an older cash made it, `sh.exe` is added.
    std::fs::remove_file(&sh).unwrap();
    let added = run(&exe, &["--agent-bash"]);
    assert!(text(&added.stdout).contains("made, links"));
    assert!(cash_win32::fs::same_file(&sh, &exe));

    // A link to an older cash.exe, as a build in place leaves one, is made again.
    std::fs::remove_file(&link).unwrap();
    std::fs::write(&link, b"an older cash").unwrap();
    let remade = run(&exe, &["--agent-bash"]);
    assert!(
        text(&remade.stdout).contains("made, links"),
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

/// A copy of cash with its links made.
fn copy_with_links(name: &str) -> PathBuf {
    let exe = copy_of_cash(name);
    let made = run(&exe, &["--agent-bash"]);
    assert!(made.status.success(), "{}", text(&made.stderr));
    exe
}

/// `exe ARGS` with `PATH` as given.
fn run_with_path(exe: &Path, args: &[&str], path: &str) -> crate::common::Output {
    let home = exe.parent().unwrap().join("home");
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CASH_NO_OFFER", "1")
        .env("PATH", path)
        .env_remove("CASH_AGENT_GUARD")
        .stdin(Stdio::null());
    output_of(isolate(&mut command))
}

/// The directory of `exe`'s links as cash's `PATH` spells it.
fn shells_entry(exe: &Path) -> String {
    unix_spelling(&exe.parent().unwrap().join("agent"))
}

#[test]
fn the_links_directory_is_first_on_path_in_every_mode() {
    let exe = copy_with_links("path");
    let entry = shells_entry(&exe);
    let links = exe.parent().unwrap().join("agent");
    let system = system32();
    let script = exe.with_file_name("path.sh");
    std::fs::write(&script, "echo \"$PATH\"\n").unwrap();
    let script = script.to_string_lossy().replace('\\', "/");
    let system_entry = unix_spelling(Path::new(&system));
    let prepended = format!("{entry}:{system_entry}");

    // Further on already: as given, since a parent put something before it on purpose.
    let further_on = format!("{system};{}", links.display());
    let as_given = format!("{system_entry}:{}", unix_spelling(&links));
    for (path, expected) in [(&system, &prepended), (&further_on, &as_given)] {
        for args in [
            &["-c", "echo \"$PATH\""][..],
            &["--sh", "-c", "echo \"$PATH\""],
            &["--norc", "-i", "-c", "echo \"$PATH\""],
            &[&script],
        ] {
            let out = run_with_path(&exe, args, path);
            assert!(
                out.stdout.eq_ignore_ascii_case(expected),
                "{args:?}: {} is not {expected}: {}",
                out.stdout,
                out.stderr
            );
        }
        // Started by one of the links too.
        let out = run_with_path(&links.join("bash.exe"), &["-c", "echo \"$PATH\""], path);
        assert!(out.stdout.eq_ignore_ascii_case(expected), "{}", out.stdout);
    }

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn a_program_started_from_cash_finds_cash_for_sh_and_bash() {
    let exe = copy_with_links("where");
    let links = exe.parent().unwrap().join("agent");
    let system = system32();

    // `where` searches PATH as any program does; it lists the first match first.
    for (name, args) in [("bash", "where.exe bash"), ("sh", "where.exe sh")] {
        let out = run_with_path(&exe, &["-c", args], &system);
        let first = out.stdout.lines().next().unwrap_or_default().trim();
        assert!(
            cash_win32::fs::same_file(Path::new(first), &links.join(format!("{name}.exe"))),
            "{name}: {} {}",
            out.stdout,
            out.stderr
        );
    }

    // One a program starts by name is a script's shell, not the agent's: `agentguard`,
    // which is for the `bash.exe` Claude Code starts by its path, is off.
    let batch = exe.with_file_name("probe.cmd");
    std::fs::write(&batch, "@bash -c \"shopt agentguard\"\r\n").unwrap();
    let batch = format!("'{}'", batch.to_string_lossy().replace('\\', "/"));
    let out = run_with_path(&exe, &["-c", &batch], &system);
    assert!(
        out.stdout.starts_with("agentguard") && out.stdout.ends_with("off"),
        "{} {}",
        out.stdout,
        out.stderr
    );

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn without_the_links_path_is_left_alone() {
    let exe = copy_of_cash("no-links");
    let system = system32();
    let out = run_with_path(&exe, &["-c", "echo \"$PATH\""], &system);
    assert_eq!(out.stdout, unix_spelling(Path::new(&system)));
    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn doctor_says_what_a_program_gets_for_sh_and_bash() {
    const OK: &str = "sh and bash on PATH are this cash, for programs started from cash too";
    let exe = copy_of_cash("doctor");
    let system = system32();

    // Without the links, `sh` is nothing on a bare PATH; `bash` is WSL's where it is
    // installed, so only `sh` is asked for here.
    let report = run_with_path(&exe, &["doctor"], &system).stdout;
    let finding = doctor_finding(&report, "a program started from cash gets").unwrap();
    assert_eq!(finding.level, "WARN", "{report}");
    assert!(finding.text.ends_with("nothing for sh"), "{report}");
    assert!(
        finding
            .fix
            .unwrap_or_default()
            .ends_with("cash --agent-bash"),
        "{report}"
    );

    // With them, from another program and from cash.
    let made = run(&exe, &["--agent-bash"]);
    assert!(made.status.success(), "{}", text(&made.stderr));
    for args in [&["doctor"][..], &["-c", "cash doctor; :"]] {
        let report = run_with_path(&exe, args, &system).stdout;
        let finding = doctor_finding(&report, OK);
        assert!(finding.is_some_and(|f| f.level == "ok"), "{report}");
    }

    // A PATH changed after cash started: the directory is there and does not win.
    let report = run_with_path(&exe, &["-c", "PATH=${PATH#*:}; cash doctor; :"], &system).stdout;
    let finding = doctor_finding(&report, "a program started from cash gets").unwrap();
    assert_eq!(finding.level, "WARN", "{report}");
    assert!(finding.text.ends_with("/agent is not on PATH"), "{report}");
    assert!(
        finding
            .fix
            .unwrap_or_default()
            .starts_with("cash puts it first only when"),
        "{report}"
    );

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}
