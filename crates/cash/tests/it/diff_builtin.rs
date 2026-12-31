//! `diff` and `cmp`: uutils diffutils' tools behind GNU diffutils 3.12's interface.
//!
//! Both are checked against GNU diffutils case by case: the scripts in `tests/oracle`
//! ran under the real tools in WSL to make the `.out` files, and run here under cash.
//! Where cash differs on purpose, the expected text is replaced in the test, with the
//! reason beside it, so a difference cannot hide in the golden file. The rest is what
//! only shows under cash: the zone of the header times, the shell's view of the two
//! tools, their help page and doctor's.

#![allow(
    clippy::tests_outside_test_module,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction"
)]

use std::process::Command;
use std::time::{Duration, SystemTime};

use crate::common::{CASH, Scratch, cash_command, isolate, output_of, run, run_in};
use crate::small_tools::{golden, run_oracle_script, with_divergence};

#[test]
fn diff_matches_gnu_diffutils() {
    let expected = with_divergence(
        &golden("diff_cases"),
        // The version line names cash's own tool and what it is made of.
        "diff (GNU diffutils) 3.12\ndiff (GNU diffutils) 3.12\n",
        "diff (cash): GNU diffutils 3.12's options, from uutils diffutils\n\
         diff (cash): GNU diffutils 3.12's options, from uutils diffutils\n",
    );
    assert_eq!(run_oracle_script("diff_cases"), expected);
}

#[test]
fn cmp_matches_gnu_diffutils() {
    let expected = with_divergence(
        &golden("cmp_cases"),
        // The version line names cash's own tool and what it is made of.
        "cmp (GNU diffutils) 3.12\ncmp (GNU diffutils) 3.12\n",
        "cmp (cash): GNU diffutils 3.12's options, from uutils diffutils\n\
         cmp (cash): GNU diffutils 3.12's options, from uutils diffutils\n",
    );
    assert_eq!(run_oracle_script("cmp_cases"), expected);
}

/// The `---`/`+++` headers show the files' times in the zone `TZ` names, as GNU's do,
/// and an absent file (`-N`) the epoch.
#[test]
fn header_times_follow_tz() {
    let dir = Scratch::new("diff-tz");
    std::fs::write(dir.join("a"), "x\n").unwrap();
    std::fs::write(dir.join("b"), "y\n").unwrap();
    // 2024-01-02 03:04:05 UTC.
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_704_164_645);
    for name in ["a", "b"] {
        std::fs::File::options()
            .write(true)
            .open(dir.join(name))
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    let headers = |tz: &str, script: &str| {
        let out = output_of(
            cash_command()
                .args(["-c", script])
                .current_dir(dir.path())
                .env("TZ", tz),
        );
        out.stdout
            .lines()
            .take(2)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        headers("UTC", "diff -u a b"),
        [
            "--- a\t2024-01-02 03:04:05.000000000 +0000",
            "+++ b\t2024-01-02 03:04:05.000000000 +0000"
        ]
    );
    assert_eq!(
        headers("Europe/Brussels", "diff -u a b"),
        [
            "--- a\t2024-01-02 04:04:05.000000000 +0100",
            "+++ b\t2024-01-02 04:04:05.000000000 +0100"
        ]
    );
    assert_eq!(
        headers("JST-9", "diff -c a b"),
        [
            "*** a\t2024-01-02 12:04:05.000000000 +0900",
            "--- b\t2024-01-02 12:04:05.000000000 +0900"
        ]
    );
    assert_eq!(
        headers("UTC", "diff -N -u a nosuch"),
        [
            "--- a\t2024-01-02 03:04:05.000000000 +0000",
            "+++ nosuch\t1970-01-01 00:00:00.000000000 +0000"
        ]
    );
}

/// Both are builtins of the shell, with the bundled path a script can exec (D48).
#[test]
fn diff_and_cmp_are_bundled_builtins() {
    let out = run("type -t diff cmp; command -v diff cmp");
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(
        lines.get(..2),
        Some(&["builtin", "builtin"][..]),
        "{}",
        out.stderr
    );
    // `command -v` gives the path cash runs each by, as Bash gives a program's.
    assert!(
        lines
            .get(2)
            .is_some_and(|line| line.ends_with("cash.exe/diff"))
            && lines
                .get(3)
                .is_some_and(|line| line.ends_with("cash.exe/cmp")),
        "{}",
        out.stdout
    );
    for tool in ["diff", "cmp"] {
        let out = output_of(isolate(Command::new(CASH).args([
            "--invoke-bundled",
            tool,
            "--version",
        ])));
        assert_eq!(
            out.stdout,
            format!("{tool} (cash): GNU diffutils 3.12's options, from uutils diffutils"),
            "{}",
            out.stderr
        );
    }
}

/// A script's `if diff -q`/`cmp -s` sees GNU's exit status, and a pipeline gets the
/// diff's bytes as they are, a CRLF file's carriage returns included (D20).
#[test]
fn exit_status_and_bytes_in_a_script() {
    let dir = Scratch::new("diff-script");
    std::fs::write(dir.join("crlf"), "a\r\nb\r\n").unwrap();
    std::fs::write(dir.join("lf"), "a\nb\n").unwrap();
    std::fs::write(dir.join("lf2"), "a\nb\n").unwrap();
    let out = run_in(
        dir.path(),
        "diff -q crlf lf >/dev/null; echo \"diff $?\"; \
         if cmp -s lf lf2; then echo same; fi; \
         diff --strip-trailing-cr crlf lf; echo \"stripped $?\"; \
         diff crlf lf | od -An -c | head -1 | sed 's/  */ /g'",
    );
    assert_eq!(
        out.stdout, "diff 1\nsame\nstripped 0\n 1 , 2 c 1 , 2 \\n < a \\r \\n < b",
        "{}",
        out.stderr
    );
}

/// A junction at `dir/up` back to `dir`, made with `mklink /J`, which needs no rights.
fn junction_up(dir: &std::path::Path) {
    let status = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(dir.join("up"))
        .arg(dir)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run mklink");
    assert!(status.success(), "mklink /J failed");
}

/// `diff -r` stops where both sides go round a loop, as GNU does, and says so; where
/// only one side loops it goes on, as the other side ends the walk. It walked a
/// junction back to its own directory until the path was too long (uutils diffutils
/// c0ef1edf).
#[test]
fn recursive_diff_stops_at_a_directory_loop() {
    let dir = Scratch::new("diff-loop");
    for (name, text) in [("d1", "a\n"), ("d2", "b\n"), ("d3", "a\n")] {
        std::fs::create_dir(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("f"), text).unwrap();
    }
    junction_up(&dir.join("d1"));
    junction_up(&dir.join("d2"));
    std::fs::create_dir(dir.join("d3").join("up")).unwrap();
    std::fs::write(dir.join("d3").join("up").join("f"), "a\n").unwrap();
    let out = run_in(dir.path(), "diff -r d1 d2; echo \"rc=$?\"");
    assert_eq!(out.stdout, "diff -r d1/f d2/f\n1c1\n< a\n---\n> b\nrc=2");
    assert_eq!(
        out.stderr.trim_end(),
        "diff: d1/up: recursive directory loop"
    );
    let out = run_in(dir.path(), "diff -r d1 d3; echo \"rc=$?\"");
    assert_eq!(out.stdout, "Only in d1/up: up\nrc=1", "{}", out.stderr);
}

/// `-E` with a tab size near the largest GNU takes compares at once and rightly: a
/// line of that many spaces was made for the comparison, and cash aborted on it
/// (uutils diffutils b02bc865); GNU diff itself takes minutes over it.
#[test]
fn ignore_tab_expansion_with_a_huge_tab_size() {
    let dir = Scratch::new("diff-tabsize");
    std::fs::write(dir.join("h1"), "a\tb\n").unwrap();
    std::fs::write(dir.join("h2"), "a b\n").unwrap();
    std::fs::write(dir.join("h3"), "a\t\tb\n").unwrap();
    let out = run_in(
        dir.path(),
        "t=--tabsize=4611686018427387904; diff -E $t h1 h2 >/dev/null; echo \"rc=$?\"; \
         diff -E $t h1 h1; echo \"rc=$?\"; diff -E $t h1 h3 >/dev/null; echo \"rc=$?\"; \
         diff -E --tabsize=8 h1 h1; echo \"rc=$?\"",
    );
    assert_eq!(out.stdout, "rc=1\nrc=0\nrc=1\nrc=0", "{}", out.stderr);
}

/// `-D NAME` merges the two files between preprocessor lines, carriage returns kept in
/// the files' own lines, and writes equal files out once, as GNU diff 3.12 does.
#[test]
fn ifdef_writes_the_merged_file() {
    let dir = Scratch::new("diff-ifdef");
    std::fs::write(dir.join("old"), "a\nb\nc\nd\n").unwrap();
    std::fs::write(dir.join("new"), "a\nB\nd\ne").unwrap();
    std::fs::write(dir.join("crlf"), "a\r\nb\r\n").unwrap();
    std::fs::write(dir.join("crlf2"), "a\r\n").unwrap();
    let out = run_in(
        dir.path(),
        "diff -D NEW old new; echo \"rc=$?\"; diff --ifdef=NEW - old < old; echo \"rc=$?\"; \
         diff -DNEW crlf crlf2 | tr '\\r' '~'",
    );
    assert_eq!(
        out.stdout,
        "a\n#ifndef NEW\nb\nc\n#else /* NEW */\nB\n#endif /* NEW */\nd\n\
         #ifdef NEW\ne\n#endif /* NEW */\nrc=1\n\
         a\nb\nc\nd\nrc=0\n\
         a~\n#ifndef NEW\nb~\n#endif /* ! NEW */",
        "{}",
        out.stderr
    );
}

/// `-D` is an output style of its own, and has no form for two directories.
#[test]
fn ifdef_refuses_other_styles_and_directories() {
    let dir = Scratch::new("diff-ifdef-refused");
    std::fs::write(dir.join("a"), "a\n").unwrap();
    std::fs::create_dir(dir.join("d1")).unwrap();
    std::fs::create_dir(dir.join("d2")).unwrap();
    let out = run_in(
        dir.path(),
        "diff -u -D X a a; echo \"rc=$?\"; diff -r -D X d1 d2; echo \"rc=$?\"",
    );
    assert_eq!(out.stdout, "rc=2\nrc=2");
    assert_eq!(
        out.stderr.trim_end(),
        "diff: conflicting output style options\n\
         diff: Try 'diff --help' for more information.\n\
         diff: -D option not supported with directories"
    );
}

/// `help diff` is a page with the Windows notes and diff's own options; `help cmp`
/// opens the same page.
#[test]
fn help_diff_is_a_page_with_windows_notes_and_its_own_options() {
    let out = run("help -m diff");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let text = &out.stdout;
    assert!(text.starts_with("diff - "), "{text}");
    assert!(text.contains("\nDIFFERENT IN CASH\n"), "{text}");
    assert!(text.contains("--strip-trailing-cr"), "{text}");
    assert!(
        text.contains("\nSEE ALSO\n") && text.contains("crlf"),
        "{text}"
    );
    // A page written in full has its own options, and no `--help` after them.
    assert!(text.contains("\nOPTIONS\n"), "{text}");
    assert!(!text.contains("\nUSAGE AND OPTIONS\n"), "{text}");
    // Help speaks to the user: no spec decision numbers, rows or research files
    // (the user, 2026-10-05).
    for developer_note in ["D76", "D48", "(row", "§", "spec.md", "ROADMAP", "research/"] {
        assert!(!text.contains(developer_note), "{developer_note} in {text}");
    }
    let cmp = run("help -m cmp");
    assert_eq!(cmp.code, 0, "{}", cmp.stderr);
    // cmp's own summary, though the page is diff's.
    assert!(
        cmp.stdout
            .starts_with("cmp - Compare two files byte by byte"),
        "{}",
        cmp.stdout
    );
    assert!(
        cmp.stdout.contains("-l (every differing byte"),
        "{}",
        cmp.stdout
    );
}

/// Doctor counts both among the commands cash answers for itself, and no longer asks
/// after a `diff` on PATH.
#[test]
fn doctor_counts_diff_and_cmp_as_carried() {
    let out =
        output_of(isolate(Command::new(CASH).arg("doctor")).env("PATH", crate::common::system32()));
    assert!(!out.stdout.contains("WARN  diff"), "{}", out.stdout);
    assert!(!out.stdout.contains("diffutils"), "{}", out.stdout);
    assert!(
        out.stdout.contains("  ok    ") && out.stdout.contains(" commands built in"),
        "{}",
        out.stdout
    );
}
