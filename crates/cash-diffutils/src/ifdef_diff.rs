// This file is part of cash's copy of the uutils diffutils package (CASH-PATCHES.md).
//
// For the full copyright and license information, please view the LICENSE-*
// files that was distributed with this source code.

//! The merged file (`-D NAME`, `--ifdef=NAME`), as GNU diff prints it.
//!
//! Both files in one, the lines that differ between preprocessor lines, so that a
//! compiler given `-DNAME` reads the second file and one without it the first.

use crate::engine::Change;
use crate::params::Params;

/// The merged file for `changes`, with `name` as the macro.
///
/// A line both files have is written as the first file has it, and so is a change `-B`
/// or `-I` disregards. Every line ends in a newline, one the file lacks included, as a
/// directive after it needs a line of its own.
pub fn print(
    out: &mut Vec<u8>,
    lines0: &[&[u8]],
    lines1: &[&[u8]],
    changes: &[Change],
    name: &str,
    p: &Params,
) {
    let mut done = 0;
    for change in changes.iter().filter(|change| !change.ignore) {
        put_lines(out, &lines0[done..change.line0], p);
        done = change.line0 + change.deleted;
        let old = &lines0[change.line0..done];
        let new = &lines1[change.line1..change.line1 + change.inserted];
        let (open, close) = match (old.is_empty(), new.is_empty()) {
            (true, _) => ("ifdef", ""),
            (false, true) => ("ifndef", "! "),
            (false, false) => ("ifndef", ""),
        };
        put_directive(out, &format!("#{open} {name}"));
        put_lines(out, old, p);
        if !old.is_empty() && !new.is_empty() {
            put_directive(out, &format!("#else /* {name} */"));
        }
        put_lines(out, new, p);
        put_directive(out, &format!("#endif /* {close}{name} */"));
    }
    put_lines(out, &lines0[done..], p);
}

/// Writes a preprocessor line. It ends in a line feed alone in CRLF files too, as in
/// GNU diff.
fn put_directive(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(text.as_bytes());
    out.push(b'\n');
}

fn put_lines(out: &mut Vec<u8>, lines: &[&[u8]], p: &Params) {
    for line in lines {
        let body = line.strip_suffix(b"\n").unwrap_or(line);
        crate::utils::do_write_line(out, body, p.expand_tabs, p.tabsize).unwrap_or_default();
        out.push(b'\n');
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::field_reassign_with_default,
    clippy::assert_is_empty,
    clippy::panic_in_result_fn,
    clippy::format_collect,
    reason = "a test stops loudly, and sets the options it is about"
)]
mod tests {
    use super::*;
    use crate::engine::{script, split_lines};

    // Every expected text here is GNU diff 3.12's output for the same files.

    fn merged(a: &str, b: &str, p: &Params) -> String {
        let (l0, l1) = (split_lines(a.as_bytes()), split_lines(b.as_bytes()));
        let changes = script(&l0, &l1, p);
        let mut out = Vec::new();
        print(&mut out, &l0, &l1, &changes, "X", p);
        String::from_utf8(out).expect("text")
    }

    fn plain(a: &str, b: &str) -> String {
        merged(a, b, &Params::default())
    }

    #[test]
    fn a_change_a_deletion_and_an_insertion() {
        assert_eq!(
            plain("a\nb\nc\n", "a\nB\nc\n"),
            "a\n#ifndef X\nb\n#else /* X */\nB\n#endif /* X */\nc\n"
        );
        assert_eq!(
            plain("a\nb\nc\n", "a\nc\n"),
            "a\n#ifndef X\nb\n#endif /* ! X */\nc\n"
        );
        assert_eq!(
            plain("a\nb\nc\n", "a\nb\nx\nc\n"),
            "a\nb\n#ifdef X\nx\n#endif /* X */\nc\n"
        );
    }

    #[test]
    fn several_changes_in_one_file() {
        assert_eq!(
            plain(
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n",
                "0\n1\n2\n4\n5\n5b\n6\n7\n8x\n8y\n9\n"
            ),
            "#ifdef X\n0\n#endif /* X */\n1\n2\n#ifndef X\n3\n#endif /* ! X */\n4\n5\n\
             #ifdef X\n5b\n#endif /* X */\n6\n7\n#ifndef X\n8\n#else /* X */\n8x\n8y\n\
             #endif /* X */\n9\n#ifndef X\n10\n#endif /* ! X */\n"
        );
    }

    #[test]
    fn an_empty_side_and_equal_files() {
        assert_eq!(plain("", "a\nb\n"), "#ifdef X\na\nb\n#endif /* X */\n");
        assert_eq!(plain("a\nb\n", ""), "#ifndef X\na\nb\n#endif /* ! X */\n");
        assert_eq!(plain("", ""), "");
        assert_eq!(plain("a\nb\n", "a\nb\n"), "a\nb\n");
    }

    #[test]
    fn a_missing_final_newline_is_added() {
        let both = "a\n#ifndef X\nb\n#else /* X */\nb\n#endif /* X */\n";
        assert_eq!(plain("a\nb", "a\nb\n"), both);
        assert_eq!(plain("a\nb\n", "a\nb"), both);
        assert_eq!(plain("a\nb", "a\nb"), "a\nb\n");
        assert_eq!(plain("", "x"), "#ifdef X\nx\n#endif /* X */\n");
    }

    #[test]
    fn carriage_returns_stay_in_the_lines_and_out_of_the_directives() {
        assert_eq!(
            plain("a\r\nb\r\n", "a\r\nB\r\n"),
            "a\r\n#ifndef X\nb\r\n#else /* X */\nB\r\n#endif /* X */\n"
        );
    }

    #[test]
    fn ignored_differences_show_the_first_file() {
        let mut p = Params::default();
        p.ignore_case = true;
        assert_eq!(merged("a\nB\nc\n", "a\nb\nc\n", &p), "a\nB\nc\n");
        let mut p = Params::default();
        p.ignore_blank_lines = true;
        assert_eq!(
            merged("a\n\nb\nc\nd\n", "a\nb\nc\n\nD\n", &p),
            "a\n\nb\nc\n#ifndef X\nd\n#else /* X */\n\nD\n#endif /* X */\n"
        );
        let mut p = Params::default();
        p.ignore_regexps = vec![regex::bytes::Regex::new("^#[xyzw]").unwrap()];
        assert_eq!(
            merged("a\n#x\nb\n#y\nc\n", "a\nb\n#z\nc\n#w\nd\n", &p),
            "a\n#x\nb\n#y\nc\n#ifdef X\n#w\nd\n#endif /* X */\n"
        );
    }

    #[test]
    fn expand_tabs_reaches_every_line() {
        let mut p = Params::default();
        p.expand_tabs = true;
        assert_eq!(
            merged("a\tb\n\tc\n", "a\tb\n\td\n", &p),
            "a       b\n#ifndef X\n        c\n#else /* X */\n        d\n#endif /* X */\n"
        );
    }
}
