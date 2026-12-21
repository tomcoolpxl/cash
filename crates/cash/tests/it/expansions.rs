//! Expansions as Bash 5.3 performs them (TODO.md 12.3).

#![allow(
    clippy::tests_outside_test_module,
    reason = "an integration test is outside a test module by construction"
)]

use crate::common::run;

/// Runs each script and checks its standard output and status against Bash's.
fn check(cases: &[(&str, &str)]) {
    for &(script, expected) in cases {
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
fn lengths_and_offsets_count_characters() {
    // They counted bytes: `${#x}` of `café` was 5 and `${x: -1}` empty (LANG-09).
    check(&[
        ("x=café; echo ${#x} \"${x: -1}\" \"${x: -2:1}\"", "4 é f"),
        (
            "a=(café ü); echo ${#a[0]} ${#a[1]} \"${a[0]: -1}\"",
            "4 1 é",
        ),
        ("y=日本語; echo ${#y} \"${y: -1}\"", "3 語"),
        ("set -- héllo; echo ${#1}", "5"),
    ]);
}

#[test]
fn an_arithmetic_expression_that_expands_to_nothing_is_zero() {
    // It was a parse error that abandoned the line (LANG-10).
    check(&[
        (
            "e=; echo $(( $e )) $(( $unset )) $[ $e ] $((  ))",
            "0 0 0 0",
        ),
        ("s='   '; echo $(( $s ))", "0"),
        ("e=; (( $e )); echo $?", "1"),
        ("e=; [[ $e -eq 0 ]] && echo yes", "yes"),
    ]);
}

#[test]
fn an_integer_variable_evaluates_its_value_however_it_is_assigned() {
    // `read`, `printf -v`, array literals and `for` read names as 0 (LANG-11).
    check(&[
        ("y=3; declare -i x; read x <<< 'y*2'; echo $x", "6"),
        ("y=3; declare -i x; printf -v x '%s' 'y+10'; echo $x", "13"),
        ("y=3; declare -ia a=(y+1 2*y); echo ${a[*]}", "4 6"),
        (
            "y=3; declare -ia b; b=(y+2 y*y); b+=(y+5); echo ${b[*]}",
            "5 9 8",
        ),
        ("y=3; declare -i x; for x in y+100; do echo $x; done", "103"),
        (
            "y=3; declare -i r; read -a r <<< 'y 2*y'; echo ${r[*]}",
            "3 6",
        ),
        ("y=3; declare -iA h; h+=([j]=y*3); echo ${h[j]}", "9"),
        ("y=3; declare -i t; declare -n ref=t; ref=y+4; echo $t", "7"),
        // `pid` is not `PID`, an integer found by the case-insensitive fallback (D31).
        (
            "read -r pid <<< PID; pid2=PID; declare pid3=PID; echo $pid $pid2 $pid3",
            "PID PID PID",
        ),
    ]);
}

#[test]
fn an_arithmetic_error_in_an_integer_assignment_is_reported() {
    // It was silently 0 (LANG-11); the rest of the line is abandoned, as in Bash.
    for script in [
        "declare -i w; w=1/0; echo \"after $w\"",
        "declare -i w; read w <<< 1/0; echo \"after $w\"",
    ] {
        let out = run(script);
        assert_eq!(out.stdout, "", "{script}");
        assert!(
            out.stderr
                .contains("1/0: division by 0 (error token is \"0\")"),
            "{script}: {}",
            out.stderr
        );
    }
}

#[test]
fn an_assigned_default_expands_to_the_value_stored() {
    // It expanded to the text given, before the variable's attributes (LANG-18).
    check(&[
        ("declare -i x; echo ${x:=1+2} $x", "3 3"),
        ("declare -u u; echo ${u:=abc} $u", "ABC ABC"),
        ("declare -ia a; echo ${a[2]:=2*4}", "8"),
        ("echo ${v:=plain} $v", "plain plain"),
    ]);
}

#[test]
fn a_backslash_in_backquotes_is_removed_before_dollar_backquote_and_backslash() {
    // `\$x` and `\"` were passed on, and `\\` stayed two backslashes (LANG-13).
    check(&[
        ("x=val; echo `echo \\$x` \"`echo \\$x`\"", "val val"),
        ("echo \"`echo \\\"q\\\"`\" `echo \\\"q\\\"`", "q \"q\""),
        ("echo `echo \\\\\\\\` \"`echo \\\\\\\\`\"", "\\ \\"),
        ("echo `echo a\\`echo b\\\\\\`echo c\\\\\\`\\`d`", "abcd"),
        ("x=val; cat <<EOF\n`echo \\\"q\\\" \\$x`\nEOF", "\"q\" val"),
    ]);
}

#[test]
fn a_quoted_ampersand_in_a_replacement_is_literal() {
    // Only the replacement text's own quotes were seen: `"$r"` with `r='&&'` and `"&"`
    // put the match in, and a quoted backslash escaped the `&` after it (LANG-14).
    check(&[
        (
            "x=abc; r='&&'; echo \"${x/b/\"$r\"}\" ${x/b/\"$r\"}",
            "a&&c a&&c",
        ),
        ("x=abc; r='&&'; echo ${x/b/$r} ${x/b/&&}", "abbc abbc"),
        (
            "x=abc; echo \"${x/b/\"&\"}\" ${x/b/'&'} ${x/b/\\&}",
            "a&c a&c a&c",
        ),
        ("x=abc; echo ${x/b/'\\'&} ${x/b/\\\\&}", "a\\bc a\\bc"),
        ("x=abc; q='\\&'; echo ${x/b/$q} ${x//?/&-}", "a&c a-b-c-"),
    ]);
}

#[test]
fn an_arithmetic_command_is_traced_as_its_expanded_text() {
    // It was the parsed expression printed again: `(( x + 5 ))` for `((x+$x))`.
    let out = run("x=5; set -x; ((x+$x)); for ((i=x; i<x; i++)); do :; done");
    assert_eq!(out.stderr, "+ (( x+5 ))\n+ (( i=x ))\n+ (( i<x ))");
}

#[test]
fn an_arithmetic_command_keeps_its_blanks() {
    // The parser joined its tokens by single spaces: `((  y  ))` was traced as `(( y ))`
    // and printed by `declare -f` as `((y))`. Bash keeps the text as written; in `for ((`
    // without its leading blanks, and a part left out is `1`.
    let out = run("e=; set -x; (( 1 + $e 2 )); for ((  i=0  ;;  )); do break; done");
    assert_eq!(
        out.stderr,
        "+ ((  1 +  2  ))\n+ (( i=0   ))\n+ (( 1 ))\n+ break"
    );
    check(&[(
        "f() { ((  y  )); for (( ; i<1 ; )); do :; done; }; declare -f f",
        "f () \n{ \n    ((  y  ));\n    for ((1; i<1 ; 1))\n    do\n        :;\n    done\n}",
    )]);
}

#[test]
fn for_with_no_condition_loops() {
    // `;;` is one token, so `for ((;;))`, the endless loop, was a syntax error.
    check(&[
        (
            "n=0; for ((;;)); do ((++n == 3)) && break; done; echo $n",
            "3",
        ),
        (
            "for ((i=0;;i++)); do ((i == 2)) && break; done; echo $i",
            "2",
        ),
    ]);
}

#[test]
fn machtype_names_the_machine() {
    // It was "unknown"; `$HOSTTYPE-pc-$OSTYPE`, as Bash builds it.
    check(&[(
        "m=$HOSTTYPE-pc-windows; [[ $MACHTYPE == \"$m\" && ${BASH_VERSINFO[5]} == \"$m\" ]] && echo ok",
        "ok",
    )]);
}

#[test]
fn a_word_shaped_like_an_assignment_gets_tilde_expansion() {
    // After its `=` and its `:`s, in a command's words, `for` and `case`, as in Bash
    // outside POSIX mode; there was none (LANG-24).
    check(&[
        (
            "printf '%s\\n' a=~ a=x:~/d a[1]+=~ | sed \"s#$HOME#H#g\"",
            "a=H\na=x:H/d\na[1]+=H",
        ),
        (
            "for i in a=~; do [ \"$i\" = \"a=$HOME\" ] && echo for; done",
            "for",
        ),
        ("case a=~ in \"a=$HOME\") echo case;; esac", "case"),
        // Not a name, quoted, escaped, after a second `=`, an array element, POSIX mode.
        (
            "echo --p=~ 1a=~ \"a\"=~ \\a=~ a=\\~ a=b=~; x=(a=~); echo ${x[0]}; set -o posix; echo a=~",
            "--p=~ 1a=~ a=~ a=~ a=~ a=b=~\na=~\na=~",
        ),
    ]);
}

#[test]
fn a_regular_expression_takes_the_longest_match_at_its_leftmost_start() {
    // As POSIX says; the first alternative that worked was taken (LANG-17).
    check(&[
        ("[[ ab =~ a|ab ]] && echo ${BASH_REMATCH[*]}", "ab"),
        (
            "[[ aab =~ (a*)(ab)? ]] && echo ${BASH_REMATCH[*]}",
            "aab a ab",
        ),
        ("[[ xyz =~ y|yz ]] && echo ${BASH_REMATCH[*]}", "yz"),
        (
            "shopt -s nocasematch; [[ AB =~ a|ab ]] && echo ${BASH_REMATCH[*]}",
            "AB",
        ),
    ]);
}

#[test]
fn a_quoted_part_of_a_regular_expression_is_literal_text_in_it() {
    // A regex that began with a quote was a substring test: no BASH_REMATCH, and the rest
    // of the regex (`"x"|b`) taken as text.
    check(&[
        (
            r#"[[ abc =~ "bc" ]] && echo "<${BASH_REMATCH[0]}>""#,
            "<bc>",
        ),
        (
            r#"[[ abc =~ "x"|b ]] && echo "<${BASH_REMATCH[0]}>""#,
            "<b>",
        ),
        (r#"[[ a.c =~ "." ]] && echo "<${BASH_REMATCH[0]}>""#, "<.>"),
        (r#"[[ abc =~ "." ]] || echo no"#, "no"),
        // `-t` of what is no number is said, and 2, the line going on.
        (r#"[[ -t 1x ]] 2>/dev/null; echo "s $?""#, "s 2"),
    ]);
}

#[test]
fn globs_read_quotes_in_brackets_classes_links_and_dot_groups_as_bash_does() {
    // Each output is Git Bash 5.3's. `a[\;]b` and `a["b"]c` were taken as words, read a
    // piece at a time; `[[.a.]]` was the characters written; a last `**/` left out a link
    // to a directory; `d[/]ir` went with nullglob; `{Z..a}` failed to parse its backquote;
    // `@(.foo)` matched no dot file.
    let scratch = crate::common::Scratch::new("glob-brackets");
    std::fs::create_dir_all(scratch.join("dir/sub")).expect("mkdir");
    let junction = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J", "linkdir", "dir"])
        .current_dir(scratch.path())
        .output()
        .expect("mklink");
    assert!(junction.status.success(), "mklink /J failed");
    for (script, expected) in [
        (r#"touch 'a;b' abc; echo a[\;]b a["b"]c"#, "a;b abc"),
        (
            "case a in [[.a.]]) echo m;; esac; case - in [a[.-.]z]) echo m2;; esac",
            "m\nm2",
        ),
        ("shopt -s nullglob; echo d[/]ir", "d[/]ir"),
        (r#"printf "<%s>" {Z..a}"#, "<Z><[><><]><^><_><`><a>"),
        (
            "touch .foo foo; shopt -s extglob\necho @(.foo) !(.foo|[a-z]*)",
            ".foo !(.foo|[a-z]*)",
        ),
        ("shopt -s globstar; echo **/", "dir/ dir/sub/ linkdir/"),
        // `.` and `..` only for a written leading dot: with dotglob, `[.]*` gave them.
        (
            "shopt -u globskipdots; shopt -s dotglob; echo [.]*; echo .*",
            ".foo\n. .. .foo",
        ),
    ] {
        let out = crate::common::run_in(scratch.path(), script);
        assert_eq!(
            (out.stdout.as_str(), out.code),
            (expected, 0),
            "{script}: {}",
            out.stderr
        );
    }
}

#[test]
fn an_assignment_seeds_random_as_in_bash() {
    // It was dropped (LANG-23); the numbers are Git Bash 5.3's.
    check(&[
        (
            "RANDOM=42; echo $RANDOM $RANDOM $RANDOM",
            "17772 26794 1435",
        ),
        (
            "RANDOM=40+2; echo $RANDOM; RANDOM=-1; echo $RANDOM",
            "17772\n16807",
        ),
        ("unset RANDOM; RANDOM=5; echo $RANDOM", "5"),
    ]);
}

#[test]
fn transformations_u_and_k_do_what_bash_does() {
    // `@u` capitalised every word (LANG-19); `${a[@]@K}` gave the values only (LANG-20).
    check(&[
        ("x='hello big world'; echo \"${x@u}\"", "Hello big world"),
        ("w=(abc déf); echo \"${w[@]@u}\"", "Abc Déf"),
        (
            "a=(p 'q r'); printf '<%s>' \"${a[@]@K}\"",
            "<0 \"p\" 1 \"q r\">",
        ),
        (
            "declare -A m=([k]='$v'); printf '<%s>' \"${m[@]@K}\"",
            "<k \"\\$v\" >",
        ),
        (
            "a=(p 'q r'); printf '<%s>' ${a[@]@K}",
            "<0><\"p\"><1><\"q><r\">",
        ),
        (
            "x=hi; a=(p); printf '<%s>' \"${x@K}\" \"${a[0]@K}\"",
            "<'hi'><'p'>",
        ),
    ]);
}

/// `$$'…'` is the pid and then a quoted word, and `\$'…'` a `$` and then one: neither
/// opens ANSI-C quoting, as Bash's outputs below show (PI-12).
#[test]
fn only_a_bare_dollar_opens_ansi_c_quoting() {
    check(&[
        (r"echo $$'a\tb' | sed 's/^[0-9]*/N/'", r"Na\tb"),
        (r"echo \$'a\tb'", r"$a\tb"),
        (r"echo \\$'a\tb'", "\\a\tb"),
    ]);
}

#[test]
fn a_brace_word_before_a_redirection_is_a_word_unless_it_names_a_variable() {
    // `{name}>file` puts a new descriptor in `name`, as in Bash, only when the braces hold
    // a name and touch the operator; anything else is a word. `echo {1..3} > f` failed
    // with "failed to parse parameter '1..3'".
    let scratch = crate::common::Scratch::new("brace-word-redirection");
    for (script, expected) in [
        ("echo {1..3} > f; cat f", "1 2 3"),
        ("echo {a,b}>g; cat g", "a b"),
        ("echo {abc} > h; cat h", "{abc}"),
        (
            "echo {x}>k hi; cat k; [[ $x =~ ^[0-9]+$ ]] && echo fd",
            "hi\nfd",
        ),
        (
            "echo {a[1]}>m hi; cat m; [[ ${a[1]} ]] && echo fd",
            "hi\nfd",
        ),
    ] {
        let out = crate::common::run_in(scratch.path(), script);
        assert_eq!(
            (out.stdout.as_str(), out.code),
            (expected, 0),
            "{script}: {}",
            out.stderr
        );
    }
}

/// Edge cases of parameter expansion and arithmetic, each output Bash 5.3's. `w` shows
/// the words it is given.
#[test]
fn parameter_expansion_edge_cases_match_bash() {
    let w = r#"w() { printf '%s:' $#; printf '<%s>' "$@"; echo; }; "#;
    let cases: &[(&str, &str)] = &[
        // An unquoted `$*` in a pattern joins with IFS's first character, as a quoted one.
        (
            "set -- aa bb; IFS=-; case aa-bb in $*) echo match;; *) echo no;; esac",
            "match",
        ),
        ("set -- aa bb; IFS=-; [[ aa-bb == $* ]] && echo yes", "yes"),
        (r#"set -- aa bb; IFS=-; x=aa-bbz; echo "${x#$*}""#, "z"),
        // An empty pattern matches nothing, except at an anchor.
        (r#"xxx=endocrine; w "${xxx//$unset/*}""#, "1:<endocrine>"),
        (
            r#"e=; w "${e/#/x}"; f=ab; w "${f/#/x}" "${f/%/x}""#,
            "1:<x>\n2:<xab><abx>",
        ),
        (r#"a=/a/b; w "${a///a/}""#, "1:</b>"),
        // An offset is an arithmetic expression, `?:` and all.
        (r#"P=abcdef; w "${P:1 ? 4 : 2:1}""#, "1:<e>"),
        // An indirection through an unset name takes the default.
        (r#"w "${!9:-default}""#, "1:<default>"),
        (r#"set -- a "b c"; w "${@@A}""#, "4:<set><--><'a'><'b c'>"),
        ("echo $(( ++7 )) $(( --7 )) $(( -+-7 ))", "7 7 7"),
        // A double-quoted word inside `"${v-…}"` keeps what it quotes.
        (r#"unset dbg; w "${dbg-"'hey'"}""#, "1:<'hey'>"),
        (r#"w "${IFS+a{{\}b}""#, "1:<a{{}b>"),
        (r#"w "${v:-"~"}" "${v:-~}""#, "2:<~><~>"),
        // `"$@"` of no parameters: with empty text in the same quotes it is no word, in a
        // parameter's word one.
        (
            r#"set --; w "$x$@"; w "${@}$x"; a=(); w "$x${a[@]}"; w "$x""$@"; w "a$@""#,
            "0:<>\n0:<>\n0:<>\n1:<>\n1:<a>",
        ),
        (
            r#"set --; w "${foo:-$@}"; w "${foo-"$@"}"; foo=1; w "${foo:+$@}"; w ${foo+"$@"}"#,
            "1:<>\n1:<>\n1:<>\n0:<>",
        ),
        // In a double-quoted `${v-word}`, `'` is a character and `$'...'` ANSI-C quoting.
        (
            r#"unset v; w "${v-'"'x}" "${v-'a b'}" "${v-$'a\tb'}""#,
            "3:<''x><'a b'><a\tb>",
        ),
        (
            r"HOME=/h; unset A; echo ${A:=PATH=~/bin} ${B:-a:~/x}",
            "PATH=~/bin a:~/x",
        ),
        // In a here-document too, but for `$'...'`.
        (
            "unset v; cat <<E\n${v-\"x\"} ${v-'x'} ${v-$'x'} ${v-~}\nE",
            "x 'x' $'x' ~",
        ),
    ];
    for &(script, expected) in cases {
        let script = format!("{w}{script}");
        let out = run(&script);
        assert_eq!(
            (out.stdout.as_str(), out.code),
            (expected, 0),
            "{script}: {}",
            out.stderr
        );
    }
}

#[test]
fn a_substitution_of_output_that_is_not_utf8_goes_on() {
    // `x=$(printf 'a\377b')` failed the whole command line with "stream did not contain
    // valid UTF-8", and what followed on the line never ran. Bash keeps the byte; cash's
    // strings hold it as U+FFFD, as `read` and `$'\xff'` do, and the length is Bash's.
    check(&[
        ("x=$(printf 'a\\377b'); echo ${#x} $?", "3 0"),
        ("x=$(printf 'a\\377b' | cat); echo ${#x}", "3"),
        ("x=${ printf 'a\\377b'; }; echo ${#x}", "3"),
        ("echo \"$(printf '\\377')\" | od -An -tx1", " ef bf bd 0a"),
    ]);
}
