//! `help` and `cash help`: what `help` prints from the manual, by kind, page, topic and
//! search.
//!
//! The pages are the manual's, `crates/cash-man`; `man_pages.rs` keeps them from
//! drifting from the builtins the shell registers.

#![allow(
    clippy::tests_outside_test_module,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction"
)]

use std::process::Command;

use cash_builtins::helpdocs;

use crate::common::{CASH, isolate, output_of, run};

#[test]
fn help_lists_the_builtins_by_kind_each_with_its_summary() {
    let out = run("help");
    assert_eq!(out.code, 0, "{}", out.stderr);
    for kind in cash_man::KINDS {
        assert!(
            out.stdout.contains(&format!("\n{kind}\n")),
            "no heading `{kind}`:\n{}",
            out.stdout
        );
    }
    assert!(
        out.stdout
            .lines()
            .any(|line| line.trim_start().starts_with("cd ")
                && line.ends_with("Change the shell's working directory.")),
        "{}",
        out.stdout
    );
}

#[test]
fn help_marks_a_builtin_that_hides_a_windows_program() {
    let system32 = std::path::Path::new(
        &std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()),
    )
    .join("System32");
    if !system32.join("sort.exe").is_file() {
        return;
    }
    let out = run("help");
    assert!(
        out.stdout.lines().any(|line| line.starts_with(" +sort ")),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("sort.exe"), "{}", out.stdout);
    let page = run("help sort");
    let words = page.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains("Inside cash, sort runs this builtin"),
        "{}",
        page.stdout
    );
}

/// `help NAME` is the short form: the syntax and the examples, and where the whole
/// page is; a draft without a syntax shows the builtin's usage line.
#[test]
fn help_is_the_syntax_and_the_examples_and_points_to_man() {
    let out = run("help sed");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let text = &out.stdout;
    assert!(text.starts_with("sed - "), "{text}");
    assert!(
        text.contains("\nSYNTAX\n") && text.contains("\nEXAMPLES\n"),
        "{text}"
    );
    assert!(!text.contains("\nOPTIONS\n"), "{text}");
    assert!(
        text.contains("The whole page: man sed, or help -m sed."),
        "{text}"
    );
    let draft = run("help sort");
    assert!(draft.stdout.contains("\nSYNTAX\n"), "{}", draft.stdout);
    assert!(
        draft.stdout.contains("sort [OPTION]... [FILE]..."),
        "{}",
        draft.stdout
    );
    assert!(
        !draft.stdout.contains("\nUSAGE AND OPTIONS\n"),
        "{}",
        draft.stdout
    );
}

#[test]
fn help_sed_is_a_page_with_its_windows_notes_and_its_own_options() {
    let out = run("help -m sed");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let text = &out.stdout;
    assert!(text.starts_with("sed - "), "{text}");
    assert!(text.contains("\nDIFFERENT IN CASH\n"), "{text}");
    assert!(text.contains("CASH_EOL=lf"), "{text}");
    // A page written in full has its own options, and no `--help` after them.
    assert!(text.contains("\nOPTIONS\n"), "{text}");
    assert!(text.contains("--in-place"), "{text}");
    assert!(!text.contains("\nUSAGE AND OPTIONS\n"), "{text}");
    assert!(
        text.contains("\nSEE ALSO\n") && text.contains("crlf"),
        "{text}"
    );
    // A draft ends with the builtin's own `--help`: any of uutils' tools not written in
    // full yet, so the check stays as pages are written.
    let manual = cash_man::manual();
    if let Some(page) = manual
        .pages
        .iter()
        .find(|page| page.draft && page.kind == "Bundled coreutils, from uutils")
    {
        let draft = run(&format!("help -m {}", page.names[0]));
        assert!(
            draft.stdout.contains("\nUSAGE AND OPTIONS\n"),
            "{}",
            draft.stdout
        );
    }
    // Help speaks to the user: no spec decision numbers, rows or section signs
    // (the user, 2026-10-05).
    for developer_note in [
        "D49",
        "(row",
        "§",
        "spec.md",
        "decisions.md",
        "ROADMAP",
        "WHY\n",
    ] {
        assert!(!text.contains(developer_note), "{developer_note} in {text}");
    }
    // Not a terminal, so no colour.
    assert!(!text.contains('\x1b'), "{text}");
}

/// No builtin's `--help` has an em dash: output uses a plain hyphen (the user,
/// 2026-10-18). `start`'s had one, from its doc comment.
#[test]
fn no_builtins_help_has_an_em_dash() {
    let out =
        run("for c in $(compgen -b); do $c --help 2>&1 </dev/null | grep -q '—' && echo $c; done");
    assert_eq!(out.stdout, "", "{}", out.stderr);
}

/// The F1 screen's text is beside the topics but not one of them: `help topics` does not
/// list it, and it speaks to the user as the rest of help does, with no decision
/// numbers or file names of the project's own.
#[test]
fn the_f1_screen_is_not_a_topic_and_cites_no_developer_notes() {
    assert!(cash_man::manual().topic("f1").is_none());
    let out = run("help f1");
    assert_eq!(out.code, 1);

    let lines = helpdocs::f1::render("9.9.9", 208, 80, &helpdocs::f1::Palette::none());
    let text = lines.join("\n");
    assert!(text.starts_with(" cash 9.9.9  ·  help"), "{text}");
    for developer_note in [
        "D7",
        "(row",
        "§",
        "spec.md",
        "decisions.md",
        "ROADMAP",
        "research",
        "TODO",
    ] {
        assert!(
            !text.contains(developer_note),
            "{developer_note} in:\n{text}"
        );
    }
    assert!(!text.contains('\x1b'), "{text:?}");
    for line in &lines {
        assert!(line.chars().count() < 80, "{line}");
    }
}

#[test]
fn help_topics_lists_every_topic_and_each_one_opens() {
    let out = run("help topics");
    assert_eq!(out.code, 0, "{}", out.stderr);
    for topic in &cash_man::manual().topics {
        assert!(
            out.stdout
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("{} ", topic.file))),
            "`{}` is not listed:\n{}",
            topic.file,
            out.stdout
        );
        let page = run(&format!("help {}", topic.file));
        assert_eq!(page.code, 0, "help {}: {}", topic.file, page.stderr);
        assert_ne!(page.stdout, "");
    }
    for name in [
        "paths",
        "crlf",
        "elevation",
        "job-control",
        "keys",
        "config",
        "installing",
        "tools",
        "vars",
        "agents",
        "differences",
    ] {
        assert!(cash_man::manual().topic(name).is_some(), "no topic {name}");
    }
}

#[test]
fn help_search_finds_builtins_and_topics_with_the_line_that_matched() {
    let out = run("help search CRLF");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("sed (builtin) - "), "{}", out.stdout);
    assert!(out.stdout.contains("crlf (topic) - "), "{}", out.stdout);
    assert!(
        out.stdout
            .lines()
            .any(|line| line.starts_with("    ") && line.to_lowercase().contains("crlf")),
        "{}",
        out.stdout
    );

    let none = run("help search zzqqxx-nothing");
    assert_eq!(none.code, 1);
    assert_eq!(none.stdout, "");
}

#[test]
fn an_unknown_name_fails_and_suggests_the_closest_and_a_search() {
    let out = run("help sedd");
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("no help topics match `sedd'"),
        "{}",
        out.stderr
    );
    assert!(out.stderr.contains("Did you mean: sed"), "{}", out.stderr);
    assert!(out.stderr.contains("help search sedd"), "{}", out.stderr);
}

#[test]
fn bash_options_still_work_for_builtins_and_topics() {
    let out = run("help -d cd sed paths; help -s cd");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(
        lines.first().copied(),
        Some("cd - Change the shell's working directory.")
    );
    assert!(lines.iter().any(|line| line.starts_with("sed - ")));
    assert!(lines.iter().any(|line| line.starts_with("paths - ")));
    assert!(lines.iter().any(|line| line.starts_with("cd: cd")));
}

#[test]
fn cash_help_works_from_outside_the_shell() {
    // Not `cash_command()`: `help` is only the subcommand as cash's first argument.
    let out = output_of(isolate(Command::new(CASH).args(["help", "-d", "sed"])));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.starts_with("sed - "), "{}", out.stdout);

    // Its errors name `cash help`, not the `-c` script that runs the builtin.
    let unknown = output_of(isolate(Command::new(CASH).args(["help", "sedd"])));
    assert_eq!(unknown.code, 1);
    assert_eq!(
        unknown.stderr,
        "cash help: no help topics match `sedd'.\n\
         Did you mean: sed?\n\
         Try `cash help search sedd', `cash help topics', or `cash help' for every builtin."
    );

    let nothing = output_of(isolate(Command::new(CASH).args([
        "help",
        "search",
        "zzqqxx-nothing",
    ])));
    assert_eq!(nothing.code, 1);
    assert!(
        nothing
            .stderr
            .starts_with("cash help: nothing mentions `zzqqxx-nothing'."),
        "{}",
        nothing.stderr
    );

    let option = output_of(isolate(Command::new(CASH).args(["help", "-x"])));
    assert_eq!(
        (option.code, option.stderr.as_str()),
        (
            2,
            "cash help: -x: invalid option\ncash help: usage: cash help [-dms] [pattern ...]"
        )
    );
}

#[test]
fn help_inside_the_shell_reports_as_bash_does() {
    // `$0: line 1: help: ...`, where `$0` is the path the test ran cash by.
    let out = run("help sedd");
    assert!(
        out.stderr
            .contains(": line 1: help: no help topics match `sedd'."),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains("cash help:"), "{}", out.stderr);
    assert!(
        out.stderr.contains("Try `help search sedd'"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_script_named_help_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("help"), "echo the script ran\n").unwrap();
    let out = output_of(isolate(
        Command::new(CASH).arg("help").current_dir(dir.path()),
    ));
    assert_eq!(out.stdout, "the script ran");
}

#[test]
fn help_knows_the_reserved_words_and_takes_a_plain_word_as_a_prefix() {
    // As Bash: `help case` and `help [[` were "no help topics match", and `help -s rea`
    // matched nothing, where Bash names read, readarray and readonly.
    let out = run("help -s case if [[ until; help -d rea; help -s variables");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(
        lines.contains(&"case: case WORD in PATTERN [| PATTERN]...) COMMANDS ;; ... esac"),
        "{}",
        out.stdout
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("if: if COMMANDS; then COMMANDS; [elif")),
        "{}",
        out.stdout
    );
    assert!(lines.contains(&"[[: [[ EXPRESSION ]]"), "{}", out.stdout);
    assert!(
        lines.contains(&"until: until COMMANDS; do COMMANDS; done"),
        "{}",
        out.stdout
    );
    for name in ["read - ", "readarray - ", "readonly - "] {
        assert!(
            lines.iter().any(|line| line.starts_with(name)),
            "{name}: {}",
            out.stdout
        );
    }
    assert!(
        lines.iter().any(|line| line.starts_with("vars - ")),
        "{}",
        out.stdout
    );
    let page = run("help case");
    assert!(page.stdout.contains("case WORD in"), "{}", page.stdout);
}
