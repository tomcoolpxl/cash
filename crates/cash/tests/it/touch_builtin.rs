//! `touch`, cash's own since it was taken from uutils 0.12.0 (`cash-uutils`).

#![allow(
    clippy::tests_outside_test_module,
    reason = "an integration test is outside a test module by construction"
)]

use crate::common::{Scratch, run_in};

#[test]
fn an_operand_that_cannot_be_touched_is_said_and_the_rest_are_touched() {
    // As GNU touch: the first operand it could not touch ended the run, so `y` was never
    // made. A `"` is no character of a Windows name.
    let scratch = Scratch::new("touch-operands");
    let out = run_in(scratch.path(), r#"touch x 'a"b' y; echo "s $?"; ls"#);
    assert_eq!(out.stdout, "s 1\nx\ny", "{}", out.stderr);
    assert!(
        out.stderr.starts_with("touch: ") && out.stderr.contains("'a\"b'"),
        "{}",
        out.stderr
    );
}

#[test]
fn touch_sets_and_copies_times_and_names_the_uutils_release() {
    let scratch = Scratch::new("touch-times");
    let out = run_in(
        scratch.path(),
        "touch -d '2020-01-02 03:04' x; touch -r x y; touch -c nope; date -r y +%F; \
         [ -e nope ] || echo none; touch --version | head -1",
    );
    assert_eq!(
        out.stdout, "2020-01-02\nnone\ntouch (uutils coreutils) 0.12.0",
        "{}",
        out.stderr
    );
}

#[test]
fn a_read_only_file_takes_new_times_and_seconds_out_of_range_are_refused() {
    // With the filetime crate, a read-only file's times were refused ("Permission
    // denied"), where Git Bash's touch sets them, and `@` seconds past what the system's
    // time holds crashed touch in an overflow.
    let scratch = Scratch::new("touch-read-only");
    let out = run_in(
        scratch.path(),
        "echo x > ro; chmod a-w ro; touch -d @86400 ro; echo \"s $?\"; date -u -r ro +%F; \
         touch -d @99999999999999999 big; echo \"s $?\"; chmod u+w ro",
    );
    assert_eq!(out.stdout, "s 0\n1970-01-02\ns 1", "{}", out.stderr);
    assert!(
        out.stderr.contains("@99999999999999999") && !out.stderr.contains("panicked"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_date_before_1601_is_refused_not_a_crash() {
    // Windows keeps file times from 1601 on. jiff 0.2 panicked converting an earlier date
    // ("duration too big"), so `-d` and `-t` crashed touch with status 101; both are
    // refused now, and the file is not made. 1601 itself still works.
    let scratch = Scratch::new("touch-before-1601");
    let out = run_in(
        scratch.path(),
        "touch -d 1000-01-01 old; echo \"d $?\"; touch -t 150001010000 older; echo \"t $?\"; \
         ls; touch -d 1601-06-01 first; echo \"f $?\"; date -u -r first +%Y",
    );
    assert_eq!(out.stdout, "d 1\nt 1\nf 0\n1601", "{}", out.stderr);
    assert!(
        out.stderr.contains("1000-01-01")
            && out.stderr.contains("150001010000")
            && !out.stderr.contains("panicked"),
        "{}",
        out.stderr
    );
}
