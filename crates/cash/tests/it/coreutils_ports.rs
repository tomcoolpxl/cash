//! Fixes ported from uutils coreutils into cash's own copies of `cp` and `sort`
//! (`crates/cash-uutils`), each against what GNU's tools (Git for Windows') give.

#![allow(
    clippy::tests_outside_test_module,
    clippy::unwrap_used,
    reason = "an integration test is outside a test module by construction, and a failed \
              assumption in a test should abort it loudly"
)]

use std::path::Path;

use crate::common::run_in;

/// Every file under `dir`, with its contents: `./a=x ./b/c=y`.
fn files(dir: &Path) -> String {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_string_lossy();
                let text = std::fs::read_to_string(&path).unwrap();
                found.push(format!("./{}={}", name.replace('\\', "/"), text.trim_end()));
            }
        }
    }
    found.sort();
    found.join(" ")
}

#[test]
fn cp_no_target_directory_keeps_a_subdirectory_named_like_the_source() {
    // `cp -rT dir new` flattened `dir/dir` into `new`, and `dir/dir/g` landed in both
    // (uutils 00e4261d4).
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    run_in(
        dir,
        "mkdir -p dir/dir existing; echo outer > dir/f; echo inner > dir/dir/f; \
         echo g > dir/dir/g",
    );
    for (args, target) in [
        ("dir new", "new"),
        ("dir new2/", "new2"),
        ("dir existing", "existing"),
        ("dir/ new3", "new3"),
        ("dir/. new4", "new4"),
    ] {
        let out = run_in(dir, &format!("cp -rT {args}; echo $?"));
        assert_eq!(out.stdout, "0", "cp -rT {args}: {}", out.stderr);
        assert_eq!(
            files(&dir.join(target)),
            "./dir/f=inner ./dir/g=g ./f=outer",
            "cp -rT {args}"
        );
    }
}

#[test]
fn cp_recursive_goes_on_after_a_file_it_leaves_alone() {
    // A file `-n` left alone ended the copy of its directory, with status 0: the files
    // after it were never copied (uutils e0e9b79b7).
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    for option in ["-n", "--update=none"] {
        let out = run_in(
            dir,
            &format!(
                "rm -rf source destination; mkdir -p source destination/source; \
                 echo first > source/first; echo second > source/second; \
                 echo old > destination/source/first; cp -R {option} source destination; echo $?"
            ),
        );
        assert_eq!(out.stdout, "0", "{option}: {}", out.stderr);
        assert_eq!(
            files(&dir.join("destination")),
            "./source/first=old ./source/second=second",
            "{option}"
        );
    }
}

#[test]
fn cp_recursive_of_a_source_ending_in_dot_dot_copies_into_the_target() {
    // `cp -r src/sub/.. dst` put the files beside `dst`, not in it (uutils c8912fef9).
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    for source in ["src/sub/..", "src/sub/../"] {
        let out = run_in(
            dir,
            &format!(
                "rm -rf src dst f sub; mkdir -p src/sub dst; echo f > src/f; \
                 cp -r {source} dst; echo $?"
            ),
        );
        assert_eq!(out.stdout, "0", "{source}: {}", out.stderr);
        assert!(dir.join("dst/f").is_file(), "{source}");
        assert!(dir.join("dst/sub").is_dir(), "{source}");
        assert!(
            !dir.join("f").exists() && !dir.join("sub").exists(),
            "{source}"
        );
    }
}

#[test]
fn cp_recursive_of_a_drive_root_copies_into_the_target() {
    // `cp -r W:/ dst` said "'W:/id.dat' and 'W:/id.dat' are the same file": a root has
    // no parent, and its absolute entries took the target's place (uutils b5223da80).
    // The drive is a directory of the test's own, through `subst` on a free letter.
    struct Subst(String);
    impl Drop for Subst {
        fn drop(&mut self) {
            let _ = std::process::Command::new("subst")
                .args([self.0.as_str(), "/D"])
                .status();
        }
    }
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    std::fs::create_dir_all(dir.join("root/sub")).unwrap();
    std::fs::write(dir.join("root/id.dat"), "root file").unwrap();
    std::fs::write(dir.join("root/sub/x.txt"), "nested").unwrap();
    // From Z down; never A or B, the floppy letters, whose drives may hang a probe.
    let Some(letter) = (b'D'..=b'Z')
        .rev()
        .map(char::from)
        .find(|letter| !Path::new(&format!("{letter}:\\")).exists())
    else {
        return;
    };
    let drive = format!("{letter}:");
    let made = std::process::Command::new("subst")
        .arg(&drive)
        .arg(dir.join("root"))
        .status();
    if !made.is_ok_and(|status| status.success()) {
        return;
    }
    let _subst = Subst(drive.clone());
    for (source, dest) in [
        (format!("{drive}/"), "slash"),
        (format!("{drive}\\"), "back"),
    ] {
        std::fs::create_dir(dir.join(dest)).unwrap();
        let out = run_in(dir, &format!("cp -r '{source}' {dest}; echo $?"));
        assert_eq!(out.stdout, "0", "{source}: {}", out.stderr);
        assert_eq!(
            files(&dir.join(dest)),
            "./id.dat=root file ./sub/x.txt=nested",
            "{source}"
        );
    }
}

#[test]
fn sort_writes_an_empty_output_for_an_empty_input() {
    // `: | sort -o out` left an old `out` as it was (uutils 22d61c385).
    let scratch = tempfile::tempdir().unwrap();
    std::fs::write(scratch.path().join("out"), "stale\n").unwrap();
    let out = run_in(scratch.path(), ": | sort -o out; echo $?");
    assert_eq!(out.stdout, "0", "{}", out.stderr);
    assert_eq!(std::fs::read(scratch.path().join("out")).unwrap(), b"");
}

#[test]
fn sort_honours_a_whole_line_keys_own_reverse() {
    // A key of the whole line with an `r` of its own was sorted ascending, and one with
    // options of its own under `-r` was reversed (uutils cba889357); GNU sort's order.
    let scratch = tempfile::tempdir().unwrap();
    for (script, want) in [
        ("printf 'b\\na\\nc\\n' | sort -k1r", "c b a"),
        ("printf 'b\\na\\nc\\n' | sort -k1.1r", "c b a"),
        ("printf 'B\\na\\nc\\n' | sort -f -k1fr", "c B a"),
        ("printf '10\\n9\\n100\\n' | sort -r -n -k1n", "9 10 100"),
        ("printf 'B\\na\\nc\\n' | sort -f -r -k1f", "a B c"),
        ("printf '10\\n9\\n100\\n' | sort -n -k1nr", "100 10 9"),
    ] {
        let out = run_in(scratch.path(), script);
        assert_eq!(out.stdout.replace('\n', " "), want, "{script}");
    }
}
