//! `df` with a drive that does not answer, and where `cut` and `od` put an error among
//! their output.
//!
//! No test here asks the machine's drives but the one Windows is on: `CASH_DF_DRIVES`
//! (`cash_win32::volumes::DRIVES_VAR`) gives `df` the drives to find, with `stuck=` one
//! that takes a minute to answer.

#![allow(
    clippy::tests_outside_test_module,
    reason = "an integration test is outside a test module by construction"
)]

use std::time::{Duration, Instant};

use crate::common::{Output, Scratch, run, run_in, system_drive};

/// Less than a `stuck=` drive takes, and more than a busy machine needs for the rest.
const SOON: Duration = Duration::from_secs(40);

/// Runs `script` with `df` finding the drives `drives`; `$root` is the root of the drive
/// Windows is on, `X:/`. Fails when it took as long as a stuck drive does.
fn run_with_drives(drives: &str, script: &str) -> Output {
    let drive = system_drive();
    let drives = drives.replace("SYSTEM", &format!("{drive}\\"));
    let started = Instant::now();
    let out = run(&format!(
        "export CASH_DF_DRIVES='{drives}'; root='{drive}/'; {script}"
    ));
    let took = started.elapsed();
    assert!(took < SOON, "{took:?}: {} {}", out.stdout, out.stderr);
    out
}

/// What `df` says of the stuck drive `Q:`.
const LATE: &str = r"df: Q:\: the drive does not answer; df Q:/ waits for it";

#[test]
fn df_lists_the_other_drives_when_one_does_not_answer() {
    let out = run_with_drives(r"stuck=Q:\;SYSTEM", "df --output=source,target");
    let root = format!("{}\\", system_drive());
    let rows: Vec<Vec<&str>> = out
        .stdout
        .lines()
        .map(|row| row.split_whitespace().collect())
        .collect();
    assert_eq!(
        rows,
        [
            vec!["Filesystem", "Mounted", "on"],
            vec![root.as_str(), root.as_str()]
        ],
        "{}",
        out.stderr
    );
    assert_eq!(out.stderr.trim_end(), LATE);
    assert_eq!(out.code, 1);
}

#[test]
fn a_df_with_a_stuck_drive_ends_a_pipeline_as_soon() {
    // The helper left behind holds neither the pipe nor the shell.
    let out = run_with_drives(
        r"stuck=Q:\;SYSTEM",
        "df 2>&1 | cat | wc -l; echo ${PIPESTATUS[0]}; echo $(df 2>&1 | grep -c answer)",
    );
    let lines: Vec<&str> = out.stdout.split_whitespace().collect();
    assert_eq!(lines, ["3", "1", "1"], "{}", out.stderr);
}

#[test]
fn df_with_no_drive_that_answers_names_it_and_no_more() {
    let out = run_with_drives(r"stuck=Q:\", "df");
    assert_eq!(out.stdout, "");
    assert_eq!(out.stderr.trim_end(), LATE);
    assert_eq!(out.code, 1);
}

#[test]
fn df_of_a_file_asks_no_other_drive() {
    let out = run_with_drives(
        r"stuck=Q:\;SYSTEM",
        "type=$(df --output=fstype \"$root\" | tail -1); \
         for o in '' -a -l -T \"-t $type\" '-x none'; do df $o \"$root\" \"$SYSTEMROOT\" | wc -l; done",
    );
    assert_eq!(out.stderr, "");
    let lines: Vec<&str> = out.stdout.split_whitespace().collect();
    assert_eq!(lines, ["3"; 6]);
}

#[test]
fn a_helper_answers_as_the_drive_does() {
    // `wait`: this is not about how soon a busy machine starts a process.
    let columns = "df --output=source,fstype,size,target";
    let own = run_with_drives("wait=30;SYSTEM", columns);
    let helped = run_with_drives("wait=30;helper=SYSTEM", columns);
    assert_eq!(own.code, 0, "{}", own.stderr);
    assert_eq!(own.stdout.lines().count(), 2, "{}", own.stdout);
    assert_eq!(helped.stdout, own.stdout, "{}", helped.stderr);
    assert_eq!((helped.stderr.as_str(), helped.code), ("", 0));
}

#[test]
fn cut_says_an_error_after_the_output_before_it() {
    let scratch = Scratch::new("cut-errors");
    let out = run_in(
        scratch.path(),
        "printf 'one:1\\n' > a; printf 'two:2\\n' > b; \
         for o in -c1-3 '-d: -f1'; do cut $o a nosuch b . a 2>&1; echo $?; done",
    );
    let once = "one\ncut: nosuch: No such file or directory\ntwo\n\
                cut: .: Is a directory\none\n1\n";
    assert_eq!(out.stdout.trim_end(), once.repeat(2).trim_end());
}

#[test]
fn od_says_an_error_after_the_full_rows_before_it() {
    let scratch = Scratch::new("od-errors");
    let out = run_in(
        scratch.path(),
        "printf 'abcdefgh' > a; printf 'ABCD' > b; e='s/^od: .*/ERROR/'; \
         echo full; od -An -c -w4 a nosuch b 2>&1 | sed \"$e\"; \
         echo partial; od -An -c -w6 a nosuch b 2>&1 | sed \"$e\"; \
         echo first; od -An -c -w4 nosuch b 2>&1 | sed \"$e\"; \
         echo last; od -An -c -w6 b nosuch 2>&1 | sed \"$e\"; \
         echo repeated; od -An -c -w4 b nosuch b 2>&1 | sed \"$e\"; \
         printf 'text\\0' > s; echo strings; od -An -S3 s nosuch s 2>&1 | sed \"$e\"; \
         echo limit; od -An -c -w4 -N8 a nosuch b 2>&1 | sed \"$e\"",
    );
    let expected = "full\n   a   b   c   d\n   e   f   g   h\nERROR\n   A   B   C   D\n\
         partial\n   a   b   c   d   e   f\nERROR\n   g   h   A   B   C   D\n\
         first\nERROR\n   A   B   C   D\n\
         last\nERROR\n   A   B   C   D\n\
         repeated\n   A   B   C   D\nERROR\n*\n\
         strings\ntext\nERROR\ntext\n\
         limit\n   a   b   c   d\n   e   f   g   h";
    assert_eq!(out.stdout.trim_end(), expected, "{}", out.stderr);
}

/// A bare `/c` was handed to the tools as written, which Windows reads as a `c` at the
/// root of the current drive: `df /c` found nothing, `mkdir /c` made it.
#[test]
fn a_bare_drive_is_that_drive() {
    let scratch = Scratch::new("bare-drive");
    let path = scratch.path().to_string_lossy().into_owned();
    let drive = path.split(':').next().unwrap_or_default().to_lowercase();
    let out = run_in(
        scratch.path(),
        &format!(
            "for d in /{drive} /{drive}/; do realpath $d; readlink -f $d; \
             df $d | tail -1 | cut -c1-3; done; touch -c -r /{drive} nosuch; echo $?"
        ),
    );
    let root = format!("{}:/", drive.to_uppercase());
    assert_eq!(
        out.stdout.trim_end(),
        format!(
            "{}0",
            format!("{root}\n{root}\n{}\n", root.replace('/', "\\")).repeat(2)
        ),
        "{}",
        out.stderr
    );
}
