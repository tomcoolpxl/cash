//! The name a cash is started by, when a cash starts it as `bash` or `sh` (D7) or with
//! `exec -a` (EXE-12).
//!
//! Bash takes `$0`, and POSIX mode for `sh`, from `argv[0]`. Windows gives a program none
//! of its own, and `bash -c 'echo $0'` printed cash's path; `sh` was not POSIX. A cash
//! now tells the cash it starts the name, through `CASH_ARGV0`, which goes no further.
//! And `exec bash` ran Git's bash, found on `PATH`, rather than cash.

#![allow(
    clippy::tests_outside_test_module,
    clippy::literal_string_with_formatting_args,
    reason = "an integration test is outside a test module by construction, and its \
              scripts' `${…}` are the shell's, not format arguments"
)]

use crate::common::{Scratch, output_of, run, run_in};

#[test]
fn a_sh_shebang_is_posix_and_a_bash_one_is_not() {
    let scratch = Scratch::new("shell-names");
    for (name, line) in [
        ("s.sh", "#!/bin/sh"),
        ("e.sh", "#!/usr/bin/env sh"),
        ("b.sh", "#!/usr/bin/env bash"),
    ] {
        std::fs::write(
            scratch.join(name),
            format!("{line}\nshopt -oq posix && echo posix; echo \"$0\"\n"),
        )
        .unwrap();
    }
    let out = run_in(scratch.path(), "./s.sh; ./e.sh; ./b.sh");
    assert_eq!(
        out.stdout, "posix\n./s.sh\nposix\n./e.sh\n./b.sh",
        "{}",
        out.stderr
    );
}

/// A name with a drive in it, `a:` or `C:prog`, is no file in a `PATH` directory. Each
/// directory was asked for it, and joining a directory and `C:prog` gives `C:prog`, so the
/// search looked on that drive: `a:` hung the shell on a floppy with a damaged disk, once for
/// every directory and extension, and `C:prog` ran a `prog.bat` from the working directory,
/// which is not on `PATH`.
#[test]
fn a_name_with_a_drive_is_not_looked_for_on_path() {
    let scratch = Scratch::new("drive-name");
    std::fs::write(scratch.join("prog.bat"), "@echo ran\r\n").unwrap();
    let drive: String = scratch.path().to_str().unwrap().chars().take(2).collect();
    let out = run_in(
        scratch.path(),
        &format!("{drive}prog; echo \"status $?\"; type -P {drive}prog || echo none"),
    );
    assert_eq!(out.stdout, "status 127\nnone", "{}", out.stderr);
    assert!(out.stderr.contains("command not found"), "{}", out.stderr);
}

/// A Windows `PATH` entry in quotes, which cmd and Git Bash search, was no directory to
/// cash; and an entry with a stray quote, as an installer left one, went on to the programs
/// cash started, where `env` and cmd took every entry after it as part of the quoted one.
#[test]
fn a_quote_in_a_windows_path_entry_hides_no_command() {
    let scratch = Scratch::new("quoted-path");
    let tools = scratch.join("tool dir");
    std::fs::create_dir(&tools).unwrap();
    std::fs::write(tools.join("quoted-tool.bat"), "@echo ran %1\r\n").unwrap();
    let (tools, system32) = (tools.display(), crate::common::system32());
    for path in [
        format!("\"{tools}\";{system32}"),
        format!("{system32}\\none\";{tools};{system32}"),
    ] {
        let mut command = crate::common::cash_command();
        command.env("PATH", &path).args([
            "-c",
            "quoted-tool shell; env quoted-tool env; cmd /c 'quoted-tool cmd'",
        ]);
        let out = output_of(&mut command);
        assert_eq!(
            // cmd ends the lines of `echo` with a carriage return too.
            out.stdout.replace('\r', ""),
            "ran shell\nran env\nran cmd",
            "{path}: {}",
            out.stderr
        );
    }
}

#[test]
fn bash_and_sh_are_their_own_names() {
    let out = run(r#"bash -c 'echo "$0"'; sh -c 'echo "$0"'; bash -c 'bash -c "echo \$0"'"#);
    assert_eq!(out.stdout, "bash\nsh\nbash", "{}", out.stderr);
}

#[test]
fn env_and_timeout_pass_the_name_on_too() {
    let out = run(
        r#"env bash -c 'echo "$0"'; timeout 5 sh -c 'echo "$0"; shopt -oq posix && echo posix'"#,
    );
    assert_eq!(out.stdout, "bash\nsh\nposix", "{}", out.stderr);
}

#[test]
fn sh_is_posix_with_every_builtin_and_bash_is_not() {
    let out = run(r"sh -c 'shopt -oq posix && echo posix; type -t shopt'
          bash -c 'shopt -oq posix || echo not-posix'");
    assert_eq!(out.stdout, "posix\nbuiltin\nnot-posix", "{}", out.stderr);
}

#[test]
fn exec_runs_cash_for_bash_and_sh_and_passes_its_a_name() {
    let out = run(r#"(exec bash -c 'echo "${CASH_VERSION:+cash} $0"')
           bash -c 'exec -a foo bash -c "echo \$0"'
           exec sh -c 'echo "${CASH_VERSION:+cash} $0"'"#);
    assert_eq!(out.stdout, "cash bash\nfoo\ncash sh", "{}", out.stderr);
}

#[test]
fn type_a_lists_cash_first_for_bash_and_sh_as_it_runs_them() {
    // `type -a bash` listed only the `bash.exe` files on PATH, WSL's on Windows, while
    // `bash` ran cash: the list now begins with what runs.
    // `hash bash` stored WSL's too, and `type bash` then named it.
    let out = run(r#"own=$(type -P bash)
        for n in bash sh; do first=$(type -a -P "$n" | head -n 1); [ "$first" = "$own" ] && echo "$n first"; done
        [ "$(type -a -P bash | grep -cxF "$own")" = 1 ] && echo once
        hash bash; [ "$(hash -t bash)" = "$own" ] && echo hashed"#);
    assert_eq!(
        out.stdout, "bash first\nsh first\nonce\nhashed",
        "{}",
        out.stderr
    );
}

#[test]
fn cmd_takes_git_bash_s_double_slash_switches() {
    // Agents write Git Bash's `cmd //c`, which MSYS hands cmd as `/c`; cmd has no `//c`
    // and waited at its prompt. Only the switches before the command change, and the
    // tools that start a command do it too. A cmd that waits fails on stdin's end.
    let out = run(r#"exec < /dev/null
        cmd //c echo hi; cmd //d //c "echo //x"; cmd.exe //C echo up
        env cmd //c echo env; timeout 20 cmd //c echo timeout
        c=$(type -P cmd); timeout 20 "$c" //c echo path"#);
    assert_eq!(
        out.stdout.replace("\r\n", "\n"),
        "hi\n//x\nup\nenv\ntimeout\npath",
        "{}",
        out.stderr
    );
}

#[test]
fn the_name_reaches_no_other_program() {
    let out = run(
        r#"bash -c 'echo "${CASH_ARGV0-unset}"; cmd /c "set CASH_ARGV0" >nul 2>&1 || echo gone'"#,
    );
    assert_eq!(out.stdout, "unset\ngone", "{}", out.stderr);
}
