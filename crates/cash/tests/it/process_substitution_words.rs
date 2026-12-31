//! A process substitution inside a word, as Bash expands it (TODO.md 12.0).
//!
//! `--file=<(cmd)` was split into two arguments, `--file=` and the substitution's path,
//! and `f=<(cmd)` was a syntax error. The substitution is now part of its word: the word
//! expands to the text with the path in it, and the substitution lasts as long as the
//! command the word belongs to.

#![allow(
    clippy::tests_outside_test_module,
    reason = "an integration test is outside a test module by construction"
)]

use crate::common::run;

#[test]
fn a_substitution_inside_a_word_is_part_of_it() {
    for (script, expected) in [
        ("set -- --file=<(echo hi); echo $#", "1"),
        (r#"f() { cat "${1#--file=}"; }; f --file=<(echo hi)"#, "hi"),
        (r#"g=<(echo there) eval 'cat "$g"'"#, "there"),
        (r#"echo "a<(echo x)""#, "a<(echo x)"),
        ("cat <(echo standalone)", "standalone"),
    ] {
        let out = run(script);
        assert_eq!(
            (out.stdout.as_str(), out.code),
            (expected, 0),
            "{script}: {}",
            out.stderr
        );
    }
}

#[test]
fn a_substitution_in_an_assignment_ends_with_the_statement() {
    // As Bash closes its descriptor: the path names nothing by the next command.
    let out =
        run(r#"f=<(echo hi); [ -n "$f" ] && echo set; cat "$f" >/dev/null 2>&1; echo "cat $?""#);
    assert_eq!(out.stdout, "set\ncat 1", "{}", out.stderr);
}

/// Each script with what Git Bash 5.3 prints for it: a `)` or a `}` that ends no
/// substitution, and `case` where it is no reserved word.
#[test]
fn a_substitution_ends_where_its_commands_do() {
    for (script, expected) in [
        ("echo \"${ cat <<E\na ) b }\nE\n}\"", "a ) b }"),
        ("echo ${ echo a}b; }", "a}b"),
        ("echo ${ echo } ; }", "}"),
        ("echo ${ echo {a,b}; }", "a b"),
        ("echo ${ echo a # it's }\n}", "a"),
        ("x=${ if true; then echo a; fi }; echo $x", "a"),
        ("x=${ echo a; }b; echo $x", "ab"),
        ("echo $(echo case x in)", "case x in"),
        ("echo $(for case in a b; do echo $case; done)", "a b"),
        ("echo $(cat <<E; (echo a)\nx\nE\n)", "x a"),
        ("cat <<E\n$(echo a # it's )\n)\nE", "a"),
        ("cat <<E\n$(echo case x in)\nE", "case x in"),
    ] {
        let out = run(script);
        assert_eq!(
            (out.stdout.as_str(), out.stderr.as_str(), out.code),
            (expected, "", 0),
            "{script}"
        );
    }
}

/// The first `]` ended a subscript, also one of a subscript inside it.
#[test]
fn a_subscript_holds_subscripts() {
    for (script, expected) in [
        ("a=(5 6 7); b=(0 1); a[b[1] + 1]=x; echo ${a[@]}", "5 6 x"),
        (
            "a=(1 2 3 4); b=(1 2); echo ${a[b[0] + b[1]]} ${a[ b[0] ]}",
            "4 2",
        ),
        ("a=(5 6 7); b=(0 1); echo $[ a[b[1]] ] $[a[b[1]]+1]", "6 7"),
        ("b=(0 1); a=([b[1] + 1]=z); echo ${!a[@]}", "2"),
        (
            "declare -A m=([\"]\"]=1 [c[1]]=2); echo ${m[\"]\"]} ${m[c[1]]}",
            "1 2",
        ),
    ] {
        let out = run(script);
        assert_eq!(
            (out.stdout.as_str(), out.stderr.as_str(), out.code),
            (expected, "", 0),
            "{script}"
        );
    }
}
