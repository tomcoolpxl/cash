//! `agentguard`: cash as an AI agent's shell refuses a here-document, a PowerShell
//! here-string and a command cut off inside a quote, before anything of it runs; a plain
//! cash, a script file, a nested `bash -c` and a sourced function keep theirs.
#![allow(
    clippy::tests_outside_test_module,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction, and a failed \
              assumption in a test should abort it loudly"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::common::{CASH, Output, isolate};

const HERE_DOCUMENT: &str = "echo before; cat <<EOF\nhello\nEOF\n";
const HERE_DOCUMENT_LINE: &str = "cash: a here-document (<<) is not allowed in an agent's \
                                  command: write the text to a file with your file tool and \
                                  pass its path, as in `git commit -F message.txt` or \
                                  `python script.py`";
const POWERSHELL_LINE: &str = "cash: a PowerShell here-string (@' ... '@) is not Bash and \
                               would put stray @ lines in the text: write the text to a file \
                               with your file tool and pass its path, as in `git commit -F \
                               message.txt` or `python script.py`";
const CUT_OFF_LINE: &str = "cash: the command ends before that is closed, so it may have \
                            arrived cut off: nothing of it was run";

/// A directory of the test's own with a copy of the test's `cash.exe` and its
/// `agent\bash.exe` link; the copy and the link.
fn agent_copy(name: &str) -> (PathBuf, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("agent-guard")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let exe = dir.join("cash.exe");
    std::fs::copy(CASH, &exe).unwrap();
    let made = run(&exe, &["--agent-bash"], &[]);
    assert_eq!(made.code, 0, "{}", made.stderr);
    (exe, dir.join("agent").join("bash.exe"))
}

/// `exe ARGS` with `env`, a home of the test's own and nothing of the developer's.
fn run(exe: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let home = exe.parent().unwrap().join("home");
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CASH_NO_OFFER", "1")
        .env_remove("CASH_AGENT_GUARD")
        .stdin(Stdio::null());
    for (name, value) in env {
        command.env(name, value);
    }
    isolate(&mut command);
    crate::common::output_of(&mut command)
}

#[test]
fn the_agent_copy_refuses_a_here_document_before_anything_runs() {
    let (exe, link) = agent_copy("heredoc");

    let refused = run(&link, &["-c", HERE_DOCUMENT], &[]);
    assert_eq!(
        (
            refused.stdout.as_str(),
            refused.stderr.as_str(),
            refused.code
        ),
        ("", HERE_DOCUMENT_LINE, 2)
    );
    // `<<-` too, one still open at the end of the text, and the shape Claude Code's own
    // instructions give for a commit message, the here-document inside `"$(...)"`.
    for text in [
        "cat <<-EOF\n\thello\n\tEOF\n",
        "echo before; cat <<EOF\nno end",
        "git commit -m \"$(cat <<'EOF'\nfix: it's done\nEOF\n)\"",
    ] {
        let refused = run(&link, &["-c", text], &[]);
        assert_eq!((refused.stdout.as_str(), refused.code), ("", 2), "{text}");
        assert_eq!(refused.stderr, HERE_DOCUMENT_LINE, "{text}");
    }

    // As Claude Code wraps the agent's command: in an `eval` inside its own `-c` string.
    let wrapped = format!("echo wrapper; {{ eval '{HERE_DOCUMENT}' < /dev/null; }} && echo after");
    let refused = run(&link, &["-c", &wrapped], &[]);
    assert_eq!(
        (
            refused.stdout.as_str(),
            refused.stderr.as_str(),
            refused.code
        ),
        ("wrapper", HERE_DOCUMENT_LINE, 2)
    );

    // A here-string is one word on the line: allowed.
    let allowed = run(&link, &["-c", "cat <<< 'a here string'"], &[]);
    assert_eq!(
        (allowed.stdout.as_str(), allowed.code),
        ("a here string", 0)
    );

    // `<<` that is no here-document is left alone.
    let allowed = run(
        &link,
        &[
            "-c",
            "echo $((1 << 2)); echo '<<EOF'; [[ a < b ]] && echo yes",
        ],
        &[],
    );
    assert_eq!(
        (allowed.stdout.as_str(), allowed.code),
        ("4\n<<EOF\nyes", 0)
    );

    // The plain cash beside it runs the same text.
    let plain = run(&exe, &["-c", HERE_DOCUMENT], &[]);
    assert_eq!(
        (plain.stdout.as_str(), plain.code),
        ("before\nhello", 0),
        "{}",
        plain.stderr
    );

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn the_agent_copy_refuses_a_powershell_here_string() {
    let (exe, link) = agent_copy("powershell");
    let text = "git log >/dev/null; printf '%s\\n' @'\nfix: the thing\n'@\n";
    let refused = run(&link, &["-c", text], &[]);
    assert_eq!(
        (
            refused.stdout.as_str(),
            refused.stderr.as_str(),
            refused.code
        ),
        ("", POWERSHELL_LINE, 2)
    );
    let text = "printf '%s\\n' @\"\nfix: the thing\n\"@\n";
    let refused = run(&link, &["-c", text], &[]);
    assert_eq!(
        (refused.stderr.as_str(), refused.code),
        (POWERSHELL_LINE, 2)
    );

    // Plain cash runs it as Bash does, stray `@` lines and all: that is the fault guarded.
    let plain = run(&exe, &["-c", "printf '%s\\n' @'\nfix\n'@\n"], &[]);
    assert_eq!((plain.stdout.as_str(), plain.code), ("@\nfix\n@", 0));

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn the_agent_copy_runs_nothing_of_a_command_cut_off() {
    let (exe, link) = agent_copy("cutoff");
    let name = "bash";
    for (text, bash_line) in [
        (
            "echo first; echo \"abc",
            "line 1: unexpected EOF while looking for matching `\"'",
        ),
        (
            "echo first; echo 'abc",
            "line 1: unexpected EOF while looking for matching `''",
        ),
        (
            "echo first; x=$(echo hi",
            "line 2: unexpected EOF while looking for matching `)'",
        ),
        // Bash runs the first line before the error; the agent's shell runs nothing.
        (
            "echo first\nif true; then echo hi",
            "line 3: syntax error: unexpected end of file from `if' command on line 2",
        ),
    ] {
        let refused = run(&link, &["-c", text, name], &[]);
        assert_eq!(
            (
                refused.stdout.as_str(),
                refused.stderr.as_str(),
                refused.code
            ),
            (
                "",
                format!("{name}: -c: {bash_line}\n{CUT_OFF_LINE}").as_str(),
                2
            ),
            "{text}"
        );
    }

    // A syntax error that is no cut-off keeps Bash's behaviour: the line before runs.
    let bash_like = run(&link, &["-c", "echo first\necho (", name], &[]);
    assert_eq!(bash_like.stdout, "first");
    assert!(
        bash_like
            .stderr
            .ends_with("`newline'\nbash: -c: line 2: `echo ('"),
        "{}",
        bash_like.stderr
    );
    assert_eq!(bash_like.code, 2);

    // Plain cash does as Bash: the first line runs, Bash's message alone.
    let plain = run(
        &exe,
        &["-c", "echo first\nif true; then echo hi", name],
        &[],
    );
    assert_eq!(
        (plain.stdout.as_str(), plain.stderr.as_str(), plain.code),
        (
            "first",
            "bash: -c: line 3: syntax error: unexpected end of file from `if' command on line 2",
            2
        )
    );

    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

#[test]
fn the_guard_is_only_for_the_line_the_agent_typed() {
    let (exe, link) = agent_copy("scope");
    let dir = exe.parent().unwrap();

    // A script file run through the link keeps its here-documents.
    let script = dir.join("s.sh");
    std::fs::write(&script, "cat <<EOF\nfrom a file\nEOF\n").unwrap();
    let file = run(&link, &[script.to_str().unwrap()], &[]);
    assert_eq!(
        (file.stdout.as_str(), file.code),
        ("from a file", 0),
        "{}",
        file.stderr
    );

    // A `bash -c` a script or the command starts is that script's shell, not the agent's.
    let nested = run(&link, &["-c", "bash -c 'cat <<EOF\nnested\nEOF'"], &[]);
    assert_eq!(
        (nested.stdout.as_str(), nested.code),
        ("nested", 0),
        "{}",
        nested.stderr
    );

    // An `eval` in a function a sourced file defines is the user's code.
    let lib = dir.join("lib.sh");
    std::fs::write(&lib, "f() { eval \"cat <<EOF\nin a function\nEOF\"; }\n").unwrap();
    let text = format!("source '{}'; f", lib.to_str().unwrap().replace('\\', "/"));
    let sourced = run(&link, &["-c", &text], &[]);
    assert_eq!(
        (sourced.stdout.as_str(), sourced.code),
        ("in a function", 0),
        "{}",
        sourced.stderr
    );

    // The option shows, and cannot be turned off by the command it guards.
    let shown = run(
        &link,
        &[
            "-c",
            "shopt agentguard; shopt -u agentguard; shopt agentguard",
        ],
        &[],
    );
    assert_eq!(
        shown.stdout,
        "agentguard          \ton\nagentguard          \ton"
    );
    let plain = run(&exe, &["-c", "shopt agentguard"], &[]);
    assert_eq!(
        (plain.stdout.as_str(), plain.code),
        ("agentguard          \toff", 1)
    );

    // `CASH_AGENT_GUARD` decides when set, either way.
    let off = run(&link, &["-c", HERE_DOCUMENT], &[("CASH_AGENT_GUARD", "0")]);
    assert_eq!(
        (off.stdout.as_str(), off.code),
        ("before\nhello", 0),
        "{}",
        off.stderr
    );
    let on = run(&exe, &["-c", HERE_DOCUMENT], &[("CASH_AGENT_GUARD", "1")]);
    assert_eq!((on.stderr.as_str(), on.code), (HERE_DOCUMENT_LINE, 2));

    let _ = std::fs::remove_dir_all(dir);
}
