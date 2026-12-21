//! uucore's `clap_localization` entry points, for a tool that is cash's own code.
//!
//! uucore prints a command-line error itself, and after an unknown option it looks the
//! usage line up as `<tool>-usage` in its own messages, where a tool that is not a
//! crates.io crate is not (see `messages`): `tac --bogus` ended in `Usage: tac-usage`.
//! That error is clap's own here, whose usage line is the tool's command's, which has its
//! messages; every other error is still uucore's, which takes nothing from the tool's.

use std::ffi::OsString;
use std::io::{IsTerminal, Write, stderr};

use clap::error::ErrorKind;
use clap::{ArgMatches, Command, Error};
use uucore::clap_localization::ErrorFormatter;
use uucore::error::{UResult, USimpleError};

/// As uucore's: the parsed command line, or the error printed and status 1.
pub(crate) fn handle_clap_result<I, T>(cmd: Command, itr: I) -> UResult<ArgMatches>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    handle_clap_result_with_exit_code(cmd, itr, 1)
}

/// As uucore's: the parsed command line, or the error printed and `exit_code`; help and
/// version are errors with status 0, for the caller to print.
pub(crate) fn handle_clap_result_with_exit_code<I, T>(
    cmd: Command,
    itr: I,
    exit_code: i32,
) -> UResult<ArgMatches>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    cmd.try_get_matches_from(itr).map_err(|e| {
        if e.exit_code() == 0 {
            e.into()
        } else {
            USimpleError::new(print_error(&e, exit_code), "")
        }
    })
}

/// As uucore's: [`handle_clap_result_with_exit_code`], with a copy of the command line
/// first for a caret diagnostic.
pub(crate) fn handle_clap_result_with_diagnostics(
    cmd: Command,
    args: Vec<OsString>,
    exit_code: i32,
) -> UResult<(ArgMatches, Option<Vec<OsString>>)> {
    let diag_args = uucore::diagnostics::capture(&args);
    Ok((
        handle_clap_result_with_exit_code(cmd, args, exit_code)?,
        diag_args,
    ))
}

/// As uucore's: the error printed, and the process ended with `exit_code`.
pub(crate) fn handle_clap_error_with_exit_code(err: Error, exit_code: i32) -> ! {
    let code = print_error(&err, exit_code);
    std::process::exit(code);
}

/// The error on standard error; the status to end with.
pub(crate) fn print_error(err: &Error, exit_code: i32) -> i32 {
    if err.kind() != ErrorKind::UnknownArgument {
        return ErrorFormatter::new(uucore::util_name()).print_error(err, exit_code);
    }
    // In colour at a terminal, as uucore prints it.
    let rendered = err.render();
    let colour = std::env::var_os("NO_COLOR").is_none() && stderr().is_terminal();
    let _ = if colour {
        write!(stderr(), "{}", rendered.ansi())
    } else {
        write!(stderr(), "{rendered}")
    };
    exit_code
}
