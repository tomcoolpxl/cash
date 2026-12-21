// This file is part of the uutils coreutils package.
//
// For the full copyright and license information, please view the LICENSE
// file that was distributed with this source code.

// spell-checker:ignore (ToDO) datelike datetime filetime mktime strtime timelike utime DATETIME UTIME futimens
// spell-checker:ignore (FORMATS) MMDDhhmm YYYYMMDDHHMM YYMMDDHHMM YYYYMMDDHHMMS CREAT ENXIO RDONLY utimensat

pub mod error;
mod windows;

use clap::builder::{PossibleValue, ValueParser};
use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command};
use jiff::civil::Time;
use jiff::fmt::strtime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime};
use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::fs::OpenOptions;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use uucore::display::Quotable;
use uucore::error::{FromIo, UResult, USimpleError};
use uucore::parser::shortcut_value_parser::ShortcutValueParser;
use uucore::{format_usage, show};

use crate::messages::translate;

use crate::touch::error::TouchError;
use crate::touch::windows::pathbuf_from_stdout;

// cash: the tool's messages, compiled in (see `crate::messages`).
static MESSAGES: crate::messages::Messages =
    crate::messages::Messages::new(include_str!("en-US.ftl"));

/// Options contains all the possible behaviors and flags for touch.
///
/// All options are public so that the options can be programmatically
/// constructed by other crates, such as nushell. That means that this struct is
/// part of our public API. It should therefore not be changed without good reason.
///
/// The fields are documented with the arguments that determine their value.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Options {
    /// Do not create any files. Set by `-c`/`--no-create`.
    pub no_create: bool,

    /// Affect each symbolic link instead of any referenced file. Set by `-h`/`--no-dereference`.
    pub no_deref: bool,

    /// Where to get access and modification times from
    pub source: Source,

    /// If given, uses time from `source` but on given date
    pub date: Option<String>,

    /// Whether to change access time only, modification time only, or both
    pub change_times: ChangeTimes,

    /// When true, error when file doesn't exist and either `--no-dereference`
    /// was passed or the file couldn't be created
    pub strict: bool,
}

pub enum InputFile {
    /// A regular file
    Path(PathBuf),
    /// Touch stdout. `--no-dereference` will be ignored in this case.
    Stdout,
}

/// Whether to set access time only, modification time only, or both
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ChangeTimes {
    /// Change only access time
    AtimeOnly,
    /// Change only modification time
    MtimeOnly,
    /// Change both access and modification times
    Both,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Source {
    /// Use access/modification times of given file
    Reference(PathBuf),
    Timestamp(SystemTime),
    /// Use current time
    Now,
}

pub mod options {
    // Both SOURCES and sources are needed as we need to be able to refer to the ArgGroup.
    pub static SOURCES: &str = "sources";
    pub mod sources {
        pub static DATE: &str = "date";
        pub static REFERENCE: &str = "reference";
        pub static TIMESTAMP: &str = "timestamp";
    }
    pub static HELP: &str = "help";
    pub static ACCESS: &str = "access";
    pub static MODIFICATION: &str = "modification";
    pub static NO_CREATE: &str = "no-create";
    pub static NO_DEREF: &str = "no-dereference";
    pub static TIME: &str = "time";
    pub static FORCE: &str = "force";
}

static ARG_FILES: &str = "files";

mod format {
    pub(crate) const POSIX_LOCALE: &str = "%a %b %e %H:%M:%S %Y";
    pub(crate) const ISO_8601: &str = "%Y-%m-%d";
    // "%Y%m%d%H%M.%S" 15 chars
    pub(crate) const YYYYMMDDHHMM_DOT_SS: &str = "%Y%m%d%H%M.%S";
    // "%Y-%m-%d %H:%M:%S.%SS" 12 chars
    pub(crate) const YYYYMMDDHHMMSS: &str = "%Y-%m-%d %H:%M:%S.%f";
    // "%Y-%m-%d %H:%M:%S" 12 chars
    pub(crate) const YYYYMMDDHHMMS: &str = "%Y-%m-%d %H:%M:%S";
    // "%Y%m%d%H%M" 12 chars
    pub(crate) const YYYYMMDDHHMM: &str = "%Y%m%d%H%M";
    // "%Y-%m-%d %H:%M +offset"
    // Used for example in tests/touch/relative.sh
    pub(crate) const YYYYMMDDHHMM_OFFSET: &str = "%Y-%m-%d %H:%M %z";
}

// cash: times are std's `SystemTime`, set with `fs::set_times`, where uutils has the
// `filetime` crate, which since 0.2.30 only wraps them and marks itself deprecated.
// A time Windows cannot hold, before 1601, is `None`: jiff 0.2 panicked converting one
// (`touch -d 1000-01-01` crashed), and jiff 1 says so instead.
fn timestamp_to_filetime(ts: Timestamp) -> Option<SystemTime> {
    SystemTime::try_from(ts).ok()
}

fn filetime_to_zoned(ft: SystemTime) -> Option<ZonedDateTime> {
    let ts = Timestamp::try_from(ft).ok()?;
    Some(ZonedDateTime::new(ts, TimeZone::system()))
}

// cash: `parse_datetime` moves with `uu_date`, which names its version, so that `touch -d`
// reads a date as `date -d` does (.github/dependabot.yml). The one `uu_date` 0.12 takes
// is on jiff 0.2, the rest of touch on jiff 1: the reference time, always in the system's
// zone, crosses as its seconds and nanoseconds, and so does the answer.
fn for_parse_datetime(at: &ZonedDateTime) -> Option<jiff02::Zoned> {
    let ts = jiff02::Timestamp::new(
        at.timestamp().as_second(),
        at.timestamp().subsec_nanosecond(),
    )
    .ok()?;
    Some(ts.to_zoned(jiff02::tz::TimeZone::system()))
}

fn from_parse_datetime(ts: jiff02::Timestamp) -> Option<SystemTime> {
    timestamp_to_filetime(Timestamp::new(ts.as_second(), ts.subsec_nanosecond()).ok()?)
}

/// The time `seconds` from the Unix epoch, when the system's time can hold it.
fn time_from_unix_seconds(seconds: i64) -> Option<SystemTime> {
    let offset = Duration::from_secs(seconds.unsigned_abs());
    if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(offset)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(offset)
    }
}

/// Whether all characters in the string are digits.
fn all_digits(s: &str) -> bool {
    s.as_bytes().iter().all(u8::is_ascii_digit)
}

/// Convert a two-digit year string to the corresponding number.
///
/// `s` must be of length two or more. The last two bytes of `s` are
/// assumed to be the two digits of the year.
fn get_year(s: &str) -> u8 {
    let bytes = s.as_bytes();
    let n = bytes.len();
    let y1 = bytes[n - 2] - b'0';
    let y2 = bytes[n - 1] - b'0';
    10 * y1 + y2
}

/// Whether the first filename should be interpreted as a timestamp.
fn is_first_filename_timestamp(
    reference: Option<&OsString>,
    date: Option<&str>,
    timestamp: Option<&str>,
    files: &[&OsString],
) -> bool {
    timestamp.is_none()
        && reference.is_none()
        && date.is_none()
        && files.len() >= 2
        // env check is last as the slowest op
        && matches!(std::env::var("_POSIX2_VERSION").as_deref(), Ok("199209"))
        && files[0].to_str().is_some_and(is_timestamp)
}

// Check if string is a valid POSIX timestamp (8 digits or 10 digits with valid year range)
fn is_timestamp(s: &str) -> bool {
    all_digits(s) && (s.len() == 8 || (s.len() == 10 && (69..=99).contains(&get_year(s))))
}

/// Cycle the last two characters to the beginning of the string.
///
/// `s` must have length at least two.
fn shr2(s: &str) -> String {
    let n = s.len();
    let (a, b) = s.split_at(n - 2);
    let mut result = String::with_capacity(n);
    result.push_str(b);
    result.push_str(a);
    result
}

#[uucore::main]
pub fn uumain(args: impl uucore::Args) -> UResult<()> {
    let matches = uucore::clap_localization::handle_clap_result(uu_app(), args)?;

    let mut filenames: Vec<&OsString> = matches
        .get_many::<OsString>(ARG_FILES)
        .ok_or_else(|| {
            USimpleError::new(
                1,
                translate!("touch-error-missing-file-operand", "help_command" => uucore::execution_phrase().to_string()),
            )
        })?
        .collect();

    let no_deref = matches.get_flag(options::NO_DEREF);

    let reference = matches.get_one::<OsString>(options::sources::REFERENCE);
    let date = matches
        .get_one::<String>(options::sources::DATE)
        .map(ToOwned::to_owned);

    let mut timestamp = matches
        .get_one::<String>(options::sources::TIMESTAMP)
        .map(ToOwned::to_owned);

    if is_first_filename_timestamp(reference, date.as_deref(), timestamp.as_deref(), &filenames)
        && let Some(first_file) = filenames
            .first()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
    {
        timestamp = if first_file.len() == 10 {
            Some(shr2(&first_file))
        } else {
            Some(first_file)
        };
        filenames.remove(0);
    }

    let source = if let Some(reference) = reference {
        Source::Reference(PathBuf::from(reference))
    } else if let Some(ts) = timestamp {
        Source::Timestamp(parse_timestamp(&ts)?)
    } else {
        Source::Now
    };

    let files: Vec<InputFile> = filenames
        .into_iter()
        .map(|filename| {
            if filename == "-" {
                InputFile::Stdout
            } else {
                InputFile::Path(PathBuf::from(filename))
            }
        })
        .collect();

    let opts = Options {
        no_create: matches.get_flag(options::NO_CREATE),
        no_deref,
        source,
        date,
        change_times: determine_atime_mtime_change(&matches),
        strict: false,
    };

    touch(&files, &opts)?;

    Ok(())
}

pub fn uu_app() -> Command {
    Command::new("touch")
        .version(crate::UUTILS_VERSION)
        .help_template(uucore::localized_help_template("touch"))
        .about(translate!("touch-about"))
        .override_usage(format_usage(&translate!("touch-usage")))
        .infer_long_args(true)
        .disable_help_flag(true)
        .arg(
            Arg::new(options::HELP)
                .long(options::HELP)
                .help(translate!("touch-help-help"))
                .action(ArgAction::Help),
        )
        .arg(
            Arg::new(options::ACCESS)
                .short('a')
                .help(translate!("touch-help-access"))
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new(options::sources::TIMESTAMP)
                .short('t')
                .help(translate!("touch-help-timestamp"))
                .value_name("STAMP"),
        )
        .arg(
            Arg::new(options::sources::DATE)
                .short('d')
                .long(options::sources::DATE)
                .allow_hyphen_values(true)
                .help(translate!("touch-help-date"))
                .value_name("STRING")
                .conflicts_with(options::sources::TIMESTAMP),
        )
        .arg(
            Arg::new(options::FORCE)
                .short('f')
                .help("(ignored)")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new(options::MODIFICATION)
                .short('m')
                .help(translate!("touch-help-modification"))
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new(options::NO_CREATE)
                .short('c')
                .long(options::NO_CREATE)
                .help(translate!("touch-help-no-create"))
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new(options::NO_DEREF)
                .short('h')
                .long(options::NO_DEREF)
                .help(translate!("touch-help-no-deref"))
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new(options::sources::REFERENCE)
                .short('r')
                .long(options::sources::REFERENCE)
                .help(translate!("touch-help-reference"))
                .value_name("FILE")
                .value_parser(ValueParser::os_string())
                .value_hint(clap::ValueHint::AnyPath)
                .conflicts_with(options::sources::TIMESTAMP),
        )
        .arg(
            Arg::new(options::TIME)
                .long(options::TIME)
                .help(translate!("touch-help-time"))
                .value_name("WORD")
                .value_parser(ShortcutValueParser::new([
                    PossibleValue::new("atime").alias("access").alias("use"),
                    PossibleValue::new("mtime").alias("modify"),
                ])),
        )
        .arg(
            Arg::new(ARG_FILES)
                .action(ArgAction::Append)
                .num_args(1..)
                .value_parser(clap::value_parser!(OsString))
                .value_hint(clap::ValueHint::AnyPath),
        )
        .group(
            ArgGroup::new(options::SOURCES)
                .args([
                    options::sources::TIMESTAMP,
                    options::sources::DATE,
                    options::sources::REFERENCE,
                ])
                .multiple(true),
        )
}

/// Execute the touch command.
///
/// # Errors
///
/// Possible causes:
/// - The user doesn't have permission to access the file
/// - One of the directory components of the file path doesn't exist.
/// - Dangling symlink is given and -r/--reference is used.
///
/// It will return an `Err` on the first error. However, for any of the files,
/// if all of the following are true, it will print the error and continue touching
/// the rest of the files.
/// - `opts.strict` is `false`
/// - The file doesn't already exist
/// - `-c`/`--no-create` was passed (`opts.no_create`)
/// - Either `-h`/`--no-dereference` was passed (`opts.no_deref`) or the file couldn't be created
pub fn touch(files: &[InputFile], opts: &Options) -> Result<(), TouchError> {
    let (atime, mtime) = match &opts.source {
        Source::Reference(reference) => {
            let (atime, mtime) = stat(reference, !opts.no_deref)
                .map_err(|e| TouchError::ReferenceFileInaccessible(reference.to_owned(), e))?;

            (atime, mtime)
        }
        Source::Now => {
            let now = SystemTime::now();
            (now, now)
        }
        &Source::Timestamp(ts) => (ts, ts),
    };

    let (atime, mtime) = if let Some(date) = &opts.date {
        (
            parse_date(
                filetime_to_zoned(atime).ok_or(TouchError::InvalidFiletime(atime))?,
                date,
            )?,
            parse_date(
                filetime_to_zoned(mtime).ok_or(TouchError::InvalidFiletime(mtime))?,
                date,
            )?,
        )
    } else {
        (atime, mtime)
    };

    for (ind, file) in files.iter().enumerate() {
        let (path, is_stdout) = match file {
            InputFile::Stdout => (Cow::Owned(pathbuf_from_stdout()?), true),
            InputFile::Path(path) => (Cow::Borrowed(path), false),
        };
        // cash: an operand that cannot be touched is said and the rest are touched, as
        // GNU touch does; it stopped them (`touch x 'a"b' y` made no `y`).
        if let Err(e) = touch_file(&path, is_stdout, opts, atime, mtime) {
            show!(TouchError::TouchFileError {
                path: path.into_owned(),
                index: ind,
                error: e,
            });
        }
    }

    Ok(())
}

/// Create `path` if it does not exist, without ever truncating it.
///
/// Uses `O_CREAT` but deliberately not `O_TRUNC`: if an attacker plants a
/// symlink at `path` in the window between the metadata check in
/// [`touch_file`] and this open, the open follows it but must not zero the
/// symlink's target. Matches GNU touch (issue #10019).
fn create_without_truncate(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// Create or update the timestamp for a single file.
///
/// # Arguments
///
/// - `path` - The path to the file to create/update timestamp for
/// - `is_stdout` - Stdout is handled specially, see [`update_times`] for more info
/// - `atime` - Access time to set for the file
/// - `mtime` - Modification time to set for the file
fn touch_file(
    path: &Path,
    is_stdout: bool,
    opts: &Options,
    atime: SystemTime,
    mtime: SystemTime,
) -> UResult<()> {
    let filename = if is_stdout {
        OsStr::new("-")
    } else {
        path.as_os_str()
    };

    let metadata_result = if opts.no_deref {
        path.symlink_metadata()
    } else {
        path.metadata()
    };

    if let Err(e) = metadata_result {
        if e.kind() != ErrorKind::NotFound {
            return Err(e.map_err_context(
                || translate!("touch-error-setting-times-of", "filename" => filename.quote()),
            ));
        }

        if opts.no_create {
            return Ok(());
        }

        if opts.no_deref {
            let e = USimpleError::new(
                1,
                translate!("touch-error-setting-times-no-such-file", "filename" => filename.quote()),
            );
            if opts.strict {
                return Err(e);
            }
            show!(e);
            return Ok(());
        }

        if let Err(e) = create_without_truncate(path) {
            // we need to check if the path is the path to a directory (ends with a separator)
            // we can't use File::create to create a directory
            // we cannot use path.is_dir() because it calls fs::metadata which we already called
            // when stable, we can change to use e.kind() == std::io::ErrorKind::IsADirectory
            let is_directory = path.as_os_str().as_encoded_bytes().last()
                == Some(&(std::path::MAIN_SEPARATOR as u8));
            if is_directory {
                let custom_err = Error::other(translate!("touch-error-no-such-file-or-directory"));
                return Err(custom_err.map_err_context(
                    || translate!("touch-error-cannot-touch", "filename" => filename.quote()),
                ));
            }
            let e = e.map_err_context(
                || translate!("touch-error-cannot-touch", "filename" => path.quote()),
            );
            if opts.strict {
                return Err(e);
            }
            show!(e);
            return Ok(());
        }

        // Minor optimization: if no reference time, timestamp, or date was specified, we're done.
        if opts.source == Source::Now && opts.date.is_none() {
            return Ok(());
        }
    }

    update_times(path, is_stdout, opts, atime, mtime)
}

/// Returns which of the times (access, modification) are to be changed.
///
/// Note that "-a" and "-m" may be passed together; this is not an xor.
/// - If `-a` is passed but not `-m`, only access time is changed
/// - If `-m` is passed but not `-a`, only modification time is changed
/// - If neither or both are passed, both times are changed
fn determine_atime_mtime_change(matches: &ArgMatches) -> ChangeTimes {
    // If `--time` is given, Some(true) if equivalent to `-a`, Some(false) if equivalent to `-m`
    // If `--time` not given, None
    let time_access_only = if matches.contains_id(options::TIME) {
        matches
            .get_one::<String>(options::TIME)
            .map(|time| time.contains("access") || time.contains("atime") || time.contains("use"))
    } else {
        None
    };

    let atime_only = matches.get_flag(options::ACCESS) || time_access_only.unwrap_or_default();
    let mtime_only = matches.get_flag(options::MODIFICATION) || !time_access_only.unwrap_or(true);

    if atime_only && !mtime_only {
        ChangeTimes::AtimeOnly
    } else if mtime_only && !atime_only {
        ChangeTimes::MtimeOnly
    } else {
        ChangeTimes::Both
    }
}

/// Updating file access and modification times based on user-specified options
///
/// If the file is not stdout (`!is_stdout`) and `-h`/`--no-dereference` was
/// passed, then, if the given file is a symlink, its own times will be updated,
/// rather than the file it points to.
fn update_times(
    path: &Path,
    is_stdout: bool,
    opts: &Options,
    atime: SystemTime,
    mtime: SystemTime,
) -> UResult<()> {
    // If changing "only" atime or mtime, grab the existing value of the other.
    let (atime, mtime) = match opts.change_times {
        ChangeTimes::AtimeOnly => (
            atime,
            stat(path, !opts.no_deref)
                .map_err_context(
                    || translate!("touch-error-failed-to-get-attributes", "path" => path.quote()),
                )?
                .1,
        ),
        ChangeTimes::MtimeOnly => (
            stat(path, !opts.no_deref)
                .map_err_context(
                    || translate!("touch-error-failed-to-get-attributes", "path" => path.quote()),
                )?
                .0,
            mtime,
        ),
        ChangeTimes::Both => (atime, mtime),
    };

    // sets the file access and modification times for a file or a symbolic link.
    // The filename, access time (atime), and modification time (mtime) are provided as inputs.

    let times = fs::FileTimes::new().set_accessed(atime).set_modified(mtime);
    if opts.no_deref && !is_stdout {
        return fs::set_times_nofollow(path, times).map_err_context(
            || translate!("touch-error-setting-times-of-path", "path" => path.quote()),
        );
    }

    fs::set_times(path, times)
        .map_err_context(|| translate!("touch-error-setting-times-of-path", "path" => path.quote()))
}

/// If `follow` is `true`, the function will try to follow symlinks. Errors if the symlink is dangling, otherwise defaults to symlink metadata.
/// If `follow` is `false`, the function will return metadata of the symlink itself
/// Get metadata of the provided path
fn stat(path: &Path, follow: bool) -> std::io::Result<(SystemTime, SystemTime)> {
    let metadata = if follow {
        match fs::metadata(path) {
            // Successfully followed symlink
            Ok(meta) => meta,
            // Dangling symlink
            Err(e) if e.kind() == ErrorKind::NotFound => return Err(e),
            // Other error (?), try to get the symlink metadata
            Err(_) => fs::symlink_metadata(path)?,
        }
    } else {
        fs::symlink_metadata(path)?
    };

    Ok((metadata.accessed()?, metadata.modified()?))
}

fn parse_date(ref_zoned: ZonedDateTime, s: &str) -> Result<SystemTime, TouchError> {
    // This isn't actually compatible with GNU touch, but there doesn't seem to
    // be any simple specification for what format this parameter allows and I'm
    // not about to implement GNU parse_datetime.
    // http://git.savannah.gnu.org/gitweb/?p=gnulib.git;a=blob_plain;f=lib/parse-datetime.y

    // TODO: match on char count?

    // "The preferred date and time representation for the current locale."
    // "(In the POSIX locale this is equivalent to %a %b %e %H:%M:%S %Y.)"
    // time 0.1.43 parsed this as 'a b e T Y'
    // which is equivalent to the POSIX locale: %a %b %e %H:%M:%S %Y
    // Tue Dec  3 ...
    // ("%c", POSIX_LOCALE_FORMAT),
    //
    if let Ok(parsed) = strtime::parse(format::POSIX_LOCALE, s)
        .and_then(|tm| tm.to_datetime())
        .and_then(|dt| TimeZone::UTC.to_zoned_datetime(dt))
        && let Some(time) = timestamp_to_filetime(parsed.timestamp())
    {
        return Ok(time);
    }

    // Also support other formats found in the GNU tests like
    // in tests/misc/stat-nanoseconds.sh
    // or tests/touch/no-rights.sh
    for fmt in [
        format::YYYYMMDDHHMMS,
        format::YYYYMMDDHHMMSS,
        format::YYYYMMDDHHMM_OFFSET,
    ] {
        if let Ok(parsed) = strtime::parse(fmt, s)
            .and_then(|tm| tm.to_datetime())
            .and_then(|dt| TimeZone::UTC.to_zoned_datetime(dt))
            && let Some(time) = timestamp_to_filetime(parsed.timestamp())
        {
            return Ok(time);
        }
    }

    // "Equivalent to %Y-%m-%d (the ISO 8601 date format). (C99)"
    // ("%F", ISO_8601_FORMAT),
    if let Ok(zdt) = strtime::parse(format::ISO_8601, s)
        .and_then(|tm| tm.to_date())
        .and_then(|date| {
            TimeZone::system()
                .to_ambiguous_zoned_datetime(date.to_datetime(Time::midnight()))
                .unambiguous()
        })
        && let Some(filetime) = timestamp_to_filetime(zdt.timestamp())
    {
        return Ok(filetime);
    }

    // "@%s" is "The number of seconds since the Epoch, 1970-01-01 00:00:00 +0000 (UTC). (TZ) (Calculated from mktime(tm).)"
    if let Some(seconds) = s.strip_prefix('@')
        && let Ok(ts) = seconds.parse::<i64>()
        && let Some(time) = time_from_unix_seconds(ts)
    {
        return Ok(time);
    }

    if let Some(reference) = for_parse_datetime(&ref_zoned)
        && let Ok(parsed) = parse_datetime::parse_datetime_at_date(reference, s)
        && let Some(zoned) = parsed.into_zoned()
        && let Some(time) = from_parse_datetime(zoned.timestamp())
    {
        return Ok(time);
    }

    Err(TouchError::InvalidDateFormat(s.to_owned()))
}

/// Prepends 19 or 20 to the year if it is a 2 digit year
///
/// GNU `touch` behavior:
///
/// - 68 and before is interpreted as 20xx
/// - 69 and after is interpreted as 19xx
fn prepend_century(s: &str) -> UResult<String> {
    // Take the first two chars rather than byte-slicing `s[..2]`: a leading
    // multibyte char would otherwise split a UTF-8 boundary and panic.
    let first_two: String = s.chars().take(2).collect();
    let first_two_digits = first_two.parse::<u32>().map_err(|_| {
        USimpleError::new(
            1,
            translate!("touch-error-invalid-date-format", "date" => s.quote()),
        )
    })?;
    Ok(format!(
        "{}{s}",
        if first_two_digits > 68 { 19 } else { 20 }
    ))
}

/// Parses a timestamp string into a [`SystemTime`].
///
/// This function attempts to parse a string into a [`SystemTime`]
/// As expected by gnu touch -t : `[[cc]yy]mmddhhmm[.ss]`
///
/// Note that  If the year is specified with only two digits,
/// then cc is 20 for years in the range 0 … 68, and 19 for years in 69 … 99.
/// in order to be compatible with GNU `touch`.
fn parse_timestamp(s: &str) -> UResult<SystemTime> {
    use format::{YYYYMMDDHHMM, YYYYMMDDHHMM_DOT_SS};

    let current_year = || {
        Timestamp::now()
            .to_zoned_datetime(TimeZone::system())
            .year()
    };

    let (format, ts) = match s.chars().count() {
        15 => (YYYYMMDDHHMM_DOT_SS, s.to_owned()),
        12 => (YYYYMMDDHHMM, s.to_owned()),
        // If we don't add "19" or "20", we have insufficient information to parse
        13 => (YYYYMMDDHHMM_DOT_SS, prepend_century(s)?),
        10 => (YYYYMMDDHHMM, prepend_century(s)?),
        11 => (YYYYMMDDHHMM_DOT_SS, format!("{}{s}", current_year())),
        8 => (YYYYMMDDHHMM, format!("{}{s}", current_year())),
        _ => {
            return Err(USimpleError::new(
                1,
                translate!("touch-error-invalid-date-format", "date" => s.quote()),
            ));
        }
    };

    let mut dt = strtime::parse(format, &ts)
        .and_then(|parsed| parsed.to_datetime())
        .map_err(|_| {
            USimpleError::new(
                1,
                translate!("touch-error-invalid-date-format", "date" => s.quote()),
            )
        })?;

    // Jiff caps seconds at 59, but 60 is valid. It might be a leap second
    // or wrap to the next minute. But that doesn't really matter, because we
    // only care about the timestamp anyway.
    // Tested in gnu/tests/touch/60-seconds
    if dt.second() == 59 && ts.ends_with(".60") {
        dt = dt.checked_add(1.second()).map_err(|_| {
            USimpleError::new(
                1,
                translate!("touch-error-invalid-date-format", "date" => s.quote()),
            )
        })?;
    }

    // Due to daylight saving time switch, local time can jump from 1:59 AM to
    // 3:00 AM, in which case any time between 2:00 AM and 2:59 AM is not valid.
    // Jiff's `to_ambiguous_zoned_datetime(...).unambiguous()` handles this case.
    let local = TimeZone::system()
        .to_ambiguous_zoned_datetime(dt)
        .unambiguous()
        .map_err(|_| {
            USimpleError::new(
                1,
                translate!("touch-error-invalid-date-format", "date" => s.quote()),
            )
        })?;

    timestamp_to_filetime(local.timestamp()).ok_or_else(|| {
        USimpleError::new(
            1,
            translate!("touch-error-invalid-date-format", "date" => s.quote()),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::{
        ChangeTimes, Options, Source, determine_atime_mtime_change, error::TouchError, touch,
        uu_app,
    };

    #[test]
    fn test_determine_atime_mtime_change() {
        assert_eq!(
            ChangeTimes::Both,
            determine_atime_mtime_change(&uu_app().try_get_matches_from(vec!["touch"]).unwrap())
        );
        assert_eq!(
            ChangeTimes::Both,
            determine_atime_mtime_change(
                &uu_app()
                    .try_get_matches_from(vec!["touch", "-a", "-m", "--time", "modify"])
                    .unwrap()
            )
        );
        assert_eq!(
            ChangeTimes::AtimeOnly,
            determine_atime_mtime_change(
                &uu_app()
                    .try_get_matches_from(vec!["touch", "--time", "access"])
                    .unwrap()
            )
        );
        assert_eq!(
            ChangeTimes::MtimeOnly,
            determine_atime_mtime_change(
                &uu_app().try_get_matches_from(vec!["touch", "-m"]).unwrap()
            )
        );
    }

    #[test]
    fn test_invalid_filetime() {
        // cash: a time past the year 9999, which jiff cannot hold, where uutils' test
        // has a `filetime` with more than a second of nanoseconds, which std's cannot.
        let invalid_filetime = SystemTime::UNIX_EPOCH + Duration::from_secs(400_000_000_000);
        match touch(
            &[],
            &Options {
                no_create: false,
                no_deref: false,
                source: Source::Timestamp(invalid_filetime),
                date: Some("yesterday".to_owned()),
                change_times: ChangeTimes::Both,
                strict: false,
            },
        ) {
            Err(TouchError::InvalidFiletime(filetime)) => assert_eq!(filetime, invalid_filetime),
            Err(e) => panic!("Expected TouchError::InvalidFiletime, got {e}"),
            Ok(_) => panic!("Expected to error with TouchError::InvalidFiletime but succeeded"),
        }
    }

    // -t 999912312359.60 bumps the leap second one past the very last representable
    // instant in jiff's calendar (9999-12-31T23:59:59), which used to overflow the
    // civil DateTime year field via an unchecked `+=` and abort the process (SIGABRT)
    // instead of returning a normal parse error.
    #[test]
    fn test_parse_timestamp_leap_second_overflow_does_not_panic() {
        assert!(super::parse_timestamp("999912312359.60").is_err());
    }
}
