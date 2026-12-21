//
// Copyright (c) 2024-2026 Hemi Labs, Inc.
// Copyright (c) 2026 Cash project contributors.
//
// This file is part of the posixutils-rs project covered under
// the MIT License. For the full license text, please see the LICENSE
// file in the root directory of this project.
// SPDX-License-Identifier: MIT
//

//! POSIX awk for cash, absorbed from posixutils-rs (`posixutils-awk` 0.9.0). See
//! README.md for what changed on the way in.

// The workspace lints apply here as everywhere, the unsafe ones and rustc's warnings
// included (REVIEW_REPORT.md ARCH-01); this crate came from posixutils-rs written to
// other rules, so the style lints it was not written to are allowed rather than
// rewritten. The lints for code that can panic apply in full: what input can reach
// is an error awk reports, and what cannot fail says why where it is.
#![allow(
    elided_lifetimes_in_paths,
    missing_docs,
    clippy::borrow_as_ptr,
    clippy::branches_sharing_code,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::default_trait_access,
    clippy::derive_partial_eq_without_eq,
    clippy::doc_markdown,
    clippy::enum_glob_use,
    clippy::explicit_iter_loop,
    clippy::float_cmp,
    clippy::format_push_string,
    clippy::implicit_clone,
    clippy::inconsistent_struct_constructor,
    clippy::items_after_statements,
    clippy::manual_string_new,
    clippy::map_unwrap_or,
    clippy::match_wildcard_for_single_variants,
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_ref_mut,
    clippy::needless_pass_by_value,
    clippy::needless_raw_string_hashes,
    clippy::or_fun_call,
    clippy::range_plus_one,
    clippy::redundant_clone,
    clippy::ref_as_ptr,
    clippy::semicolon_if_nothing_returned,
    clippy::single_match_else,
    clippy::struct_field_names,
    clippy::too_long_first_doc_paragraph,
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref,
    clippy::uninlined_format_args,
    clippy::unnecessary_box_returns,
    clippy::unnecessary_cast,
    clippy::unnecessary_map_or,
    clippy::unnecessary_semicolon,
    clippy::unnecessary_sort_by,
    clippy::unnecessary_wraps,
    clippy::unnested_or_patterns,
    clippy::unreadable_literal,
    clippy::unused_self,
    clippy::use_self,
    clippy::useless_let_if_seq,
    reason = "posixutils-rs code, not written to the workspace's style lints"
)]

pub mod compiler;
mod diagnostics;
pub mod interpreter;
pub mod program;
pub mod regex;

use std::ffi::OsString;
use std::io::Read;

use clap::{CommandFactory, FromArgMatches, Parser};
use compiler::{SourceFile, compile_program};
pub use interpreter::set_shell;
use interpreter::{CliAssignment, interpret_with_eol};

/// Returns true when the awk program text mentions a carriage return: an
/// escape `\r`, an octal escape whose value is 13 (`\15`, `\015`), or a
/// literal CR byte that is not the CR of a CRLF line ending of the program
/// file itself. Backslash parity is respected: `\\r` is an escaped backslash
/// followed by a plain `r`. The scan is lexical (a `\r` in a comment counts
/// too), which errs on the side of treating CR as data.
fn program_mentions_cr(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                let Some(&next) = bytes.get(i + 1) else {
                    return false;
                };
                if next == b'r' {
                    return true;
                }
                if (b'0'..=b'7').contains(&next) {
                    let mut value = 0u32;
                    let mut j = i + 1;
                    while j < bytes.len() && j < i + 4 && (b'0'..=b'7').contains(&bytes[j]) {
                        value = value * 8 + u32::from(bytes[j] - b'0');
                        j += 1;
                    }
                    if value == 13 {
                        return true;
                    }
                    i = j;
                } else {
                    // Any other escaped character (including `\\` and a
                    // line-continuation newline or CRLF) is skipped whole.
                    i += 2;
                }
            }
            b'\r' => {
                if bytes.get(i + 1) != Some(&b'\n') {
                    return true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    false
}

/// Line-ending mode for this run: CR is ordinary data when `CASH_EOL=lf`
/// (case-insensitive) is set or when the program mentions a carriage return;
/// otherwise the CR of CRLF input records is hidden and restored by `print`.
fn cr_is_data(sources: &[SourceFile]) -> bool {
    let eol_lf = std::env::var("CASH_EOL").is_ok_and(|v| v.eq_ignore_ascii_case("lf"));
    eol_lf || sources.iter().any(|s| program_mentions_cr(&s.contents))
}

#[derive(Parser, Debug)]
#[command(name = "awk", about = "awk - pattern scanning and processing language")]
pub struct Args {
    // `-F` may be given more than once, as in gawk, and the last is the separator; a
    // second one was refused.
    #[arg(
        short = 'F',
        action = clap::ArgAction::Append,
        help = "Define the input field separator"
    )]
    pub separator_string: Vec<String>,

    #[arg(
        short = 'f',
        action = clap::ArgAction::Append,
        help = "Specify the program files"
    )]
    pub program_files: Vec<String>,

    #[arg(
        short = 'v',
        action = clap::ArgAction::Append,
        help = "Globals assignments, executed before the start of the program"
    )]
    pub assignments: Vec<String>,

    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub arguments: Vec<String>,
}

fn normalize_awk_args(args: Vec<OsString>) -> Vec<OsString> {
    let mut normalized = Vec::with_capacity(args.len());
    let mut iter = args.into_iter();
    if let Some(argv0) = iter.next() {
        normalized.push(argv0);
    }
    let mut after_double_dash = false;
    for arg in iter {
        if after_double_dash {
            normalized.push(arg);
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            normalized.push(arg);
            continue;
        }
        if let Some(s) = arg.to_str() {
            let attached = ["-F", "-v", "-f"]
                .into_iter()
                .find_map(|option| Some((option, s.strip_prefix(option)?)));
            if let Some((option, value)) = attached.filter(|(_, value)| !value.is_empty()) {
                normalized.push(OsString::from(option));
                normalized.push(OsString::from(value));
                continue;
            }
        }
        normalized.push(arg);
    }
    normalized
}

/// The `-F` and `-v` options in the order the command line gives them, which is the order
/// they are made in.
fn cli_assignments(args: &Args, matches: &clap::ArgMatches) -> Vec<CliAssignment> {
    let indices = |id: &str| -> Vec<usize> {
        matches
            .indices_of(id)
            .map(Iterator::collect)
            .unwrap_or_default()
    };
    let separators = indices("separator_string")
        .into_iter()
        .zip(&args.separator_string)
        .map(|(index, s)| (index, CliAssignment::FieldSeparator(s.clone())));
    let assignments = indices("assignments")
        .into_iter()
        .zip(&args.assignments)
        .map(|(index, s)| (index, CliAssignment::Assignment(s.clone())));
    let mut all: Vec<(usize, CliAssignment)> = separators.chain(assignments).collect();
    all.sort_by_key(|(index, _)| *index);
    all.into_iter().map(|(_, assignment)| assignment).collect()
}

/// Writes out what awk printed and has not written yet, and returns `code`. Output that
/// cannot be written is gawk's warning, and makes a status of 0 into 1, as in gawk; it
/// was an error and 2.
fn finish(code: i32) -> i32 {
    match interpreter::flush_stdout() {
        Ok(()) => code,
        Err(e) => {
            eprintln!(
                "awk: warning: error writing standard output: {}",
                interpreter::strerror(&e)
            );
            if code == 0 { 1 } else { code }
        }
    }
}

/// Reports an error that ended the program while it ran, after what it printed, and
/// returns 2, gawk's status for a fatal error; a syntax error is 1, in gawk as here.
/// Output that cannot be written is not reported as well, as gawk does not.
fn fatal(error: &str) -> i32 {
    let _ = interpreter::flush_stdout();
    // An error from the program's code comes placed, as gawk places it (`awk: cmd.
    // line:1: fatal: ...`); one from elsewhere, an input file that cannot be read, has
    // gawk's `awk: fatal: ` before it. It was written bare.
    if error.starts_with("awk: ") {
        eprintln!("{error}");
    } else {
        eprintln!("awk: fatal: {error}");
    }
    2
}

/// The program in `sources`, its warnings written, or the exit status after its errors are
/// written, as gawk writes them.
fn compile(sources: &[SourceFile]) -> Result<program::Program, i32> {
    use std::io::Write as _;
    match compile_program(sources) {
        Ok(program) => {
            let _ = std::io::stderr().write_all(&program.warnings);
            Ok(program)
        }
        Err(errors) => {
            let _ = std::io::stderr().write_all(errors.text());
            Err(errors.status())
        }
    }
}

/// Runs awk with the given command-line arguments and returns the exit status.
pub fn run_awk<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args_vec: Vec<OsString> = normalize_awk_args(args.into_iter().map(Into::into).collect());
    let parsed = Args::command()
        .try_get_matches_from(&args_vec)
        .and_then(|matches| Ok((Args::from_arg_matches(&matches)?, matches)));
    let (parsed_args, matches) = match parsed {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("{err}");
            return if err.use_stderr() { 2 } else { 0 };
        }
    };
    // gawk's error and status for a `-v` that is not an assignment, before the program
    // is read; it was passed over.
    if let Some(bad) = parsed_args.assignments.iter().find(|a| !a.contains('=')) {
        eprintln!("awk: `{bad}' argument to `-v' not in `var=value' form");
        return 1;
    }
    let assignments = cli_assignments(&parsed_args, &matches);

    if !parsed_args.program_files.is_empty() {
        let mut sources = Vec::new();
        for source_file in &parsed_args.program_files {
            // The program's bytes as awk keeps the data's: one that is not UTF-8 (a
            // Latin-1 accent in a string or a regex) stays a byte, as gawk reads it; the
            // file was refused as "stream did not contain valid UTF-8".
            let mut bytes = Vec::new();
            if source_file == "-" {
                if let Err(e) = std::io::stdin().read_to_end(&mut bytes) {
                    eprintln!("awk: could not read standard input: {e}");
                    return 1;
                }
            } else if interpreter::io::system_path(source_file).is_dir() {
                // gawk's words and status for each; Windows does not open a directory.
                eprintln!(
                    "awk: {source_file}:1: error: cannot read source file `{source_file}': \
                     Is a directory"
                );
                return 1;
            } else {
                match std::fs::File::open(interpreter::io::system_path(source_file)) {
                    Ok(mut file) => {
                        if let Err(e) = file.read_to_end(&mut bytes) {
                            eprintln!(
                                "awk: {source_file}:1: error: cannot read source file \
                                 `{source_file}': {}",
                                interpreter::strerror(&e)
                            );
                            return 1;
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "awk: fatal: cannot open source file `{source_file}' for reading: {}",
                            interpreter::strerror(&e)
                        );
                        return 2;
                    }
                }
            }
            sources.push(SourceFile {
                contents: interpreter::io::bytes_to_string(bytes),
                filename: source_file.clone(),
            });
        }
        let cr_is_data = cr_is_data(&sources);
        let program = match compile(&sources) {
            Ok(p) => p,
            Err(status) => return status,
        };
        match interpret_with_eol(program, &parsed_args.arguments, &assignments, cr_is_data) {
            Ok(code) => finish(code as i32),
            Err(e) => fatal(&e),
        }
    } else if !parsed_args.arguments.is_empty() {
        let sources = [SourceFile::stdin(parsed_args.arguments[0].clone())];
        let cr_is_data = cr_is_data(&sources);
        let program = match compile(&sources) {
            Ok(p) => p,
            Err(status) => return status,
        };
        match interpret_with_eol(
            program,
            &parsed_args.arguments[1..],
            &assignments,
            cr_is_data,
        ) {
            Ok(code) => finish(code as i32),
            Err(e) => fatal(&e),
        }
    } else {
        eprintln!("awk: missing program argument");
        1
    }
}

#[cfg(test)]
mod tests {
    use super::program_mentions_cr;

    #[test]
    fn detects_carriage_return_mentions() {
        assert!(program_mentions_cr(r#"{ sub(/\r$/, "") } 1"#));
        assert!(program_mentions_cr(r#"{ printf "a\015" }"#));
        assert!(program_mentions_cr(r#"{ printf "a\15" }"#));
        // At most three octal digits: `\0151` is `\015` followed by `1`.
        assert!(program_mentions_cr(r#"{ printf "\0151" }"#));
        assert!(program_mentions_cr("{ x = \"a\rb\" }"));
        assert!(program_mentions_cr(r#"{ print "\\\r" }"#));
    }

    #[test]
    fn ignores_non_carriage_return_text() {
        assert!(!program_mentions_cr("{ print }"));
        assert!(!program_mentions_cr(r#"{ print "\\r" }"#));
        assert!(!program_mentions_cr(r#"{ printf "\151" }"#));
        assert!(!program_mentions_cr("BEGIN {\r\n  print 1\r\n}\r\n"));
        assert!(!program_mentions_cr("{ print \\\r\n $1 }"));
    }
}
