//! Times in the zone `TZ` names, formatted as Git Bash formats them.
//!
//! A prompt's `\D{…}`, `printf`'s `%(…)T`, `HISTTIMEFORMAT`, the times `ls`, `stat` and
//! the archivers show, and `diff`'s headers all go through a [`Zone`]: Windows' own when
//! `TZ` is not exported, an IANA name from the time zone database jiff carries, or a
//! POSIX `TZ` with or without daylight-saving rules, read as glibc and Cygwin read it.
//! [`strftime`] takes the specifiers Git Bash's strftime (Cygwin's newlib) takes, and
//! gives nothing at all for a format holding one it does not.

use std::fmt::Write as _;
use std::time::SystemTime;

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{AmbiguousOffset, Offset, TimeZone};

/// The zone times are shown in: what an exported `TZ` names, as in Bash, else Windows'
/// own (the user, 2026-10-04).
#[derive(Clone, Debug)]
pub enum Zone {
    /// Windows' time zone: `TZ` is not exported.
    Local,
    /// An IANA name: `Europe/Brussels`, `UTC`, `EST5EDT`.
    Named(TimeZone),
    /// A POSIX `NAME±h[:mm[:ss]]`, west of Greenwich positive: `JST-9`, `UTC0`,
    /// `<+0330>-3:30`. A `TZ` that is none of these, or empty, is UTC, as in Bash.
    Fixed {
        /// What `%Z` shows.
        name: String,
        /// Its offset from UTC.
        offset: Offset,
    },
    /// A POSIX `TZ` with a daylight-saving part, `EST5EDT,M3.2.0,M11.1.0`.
    Rules(Rules),
}

impl Zone {
    /// The zone `tz`, a `TZ` value, names; `None` is Windows' own.
    #[must_use]
    pub fn from_tz(tz: Option<&str>) -> Self {
        let Some(tz) = tz else {
            return Self::Local;
        };
        let tz = tz.strip_prefix(':').unwrap_or(tz);
        if let Some(named) = named(tz) {
            return Self::Named(named);
        }
        posix(tz).unwrap_or_else(|| Self::Fixed {
            name: String::from("UTC"),
            offset: Offset::UTC,
        })
    }

    /// The offset from UTC at `when`, and the name `%Z` shows for it.
    #[must_use]
    pub fn at(&self, when: Timestamp) -> (Offset, String) {
        match self {
            Self::Local => local::at(when),
            Self::Named(zone) => {
                let info = zone.to_offset_info(when);
                (info.offset(), info.abbreviation().to_owned())
            }
            Self::Fixed { name, offset } => (*offset, name.clone()),
            Self::Rules(rules) => {
                let period = rules.period_at(when);
                (period.offset, period.name.clone())
            }
        }
    }

    /// `when` in this zone, formatted by `format`, strftime's specifiers (see
    /// [`strftime`]).
    #[must_use]
    pub fn format(&self, when: Timestamp, format: &str) -> String {
        let (offset, name) = self.at(when);
        strftime(
            &Moment {
                wall: offset.to_datetime(when),
                offset,
                name: &name,
                unix: when.as_second(),
            },
            format,
        )
    }

    /// `when` in this zone, formatted by `format` as GNU's coreutils format it (`ls`'s
    /// `--time-style`, `stat`): GNU's flags `-`, `_`, `0`, `^` and `#`, a width, `%N`'s
    /// nanoseconds and `%:z`, by jiff's strtime, which follows GNU's; the C locale's `%c`,
    /// `%x`, `%X` and `%r`; and a conversion neither knows written as it stands, as GNU
    /// writes it.
    #[must_use]
    pub fn format_gnu(&self, when: Timestamp, format: &str) -> String {
        use jiff::fmt::strtime::{BrokenDownTime, Config, PosixCustom};
        let (offset, name) = self.at(when);
        let format = gnu_for_jiff(format, &name);
        let zoned = when.to_zoned_datetime(TimeZone::fixed(offset));
        let config = Config::new().custom(PosixCustom::new()).lenient(true);
        BrokenDownTime::from(&zoned)
            .to_string_with_config(&config, &format)
            .unwrap_or_default()
    }

    /// `when`, a time the system gave, formatted as [`Self::format`] does; nothing for
    /// a time beyond the years 9999 either way.
    #[must_use]
    pub fn format_system_time(&self, when: SystemTime, format: &str) -> String {
        Timestamp::try_from(when).map_or_else(|_| String::new(), |when| self.format(when, format))
    }

    /// `when` as this zone's wall time.
    #[must_use]
    pub fn to_local(&self, when: Timestamp) -> DateTime {
        self.at(when).0.to_datetime(when)
    }

    /// A wall time in this zone as Unix seconds: the earlier of two in the hour the
    /// clocks go back, none in the hour they skip.
    #[must_use]
    pub fn local_to_unix(&self, wall: DateTime) -> Option<i64> {
        match self {
            Self::Named(zone) => match zone.to_ambiguous_timestamp(wall).offset() {
                AmbiguousOffset::Unambiguous { offset }
                | AmbiguousOffset::Fold { before: offset, .. } => {
                    offset.to_timestamp(wall).ok().map(Timestamp::as_second)
                }
                AmbiguousOffset::Gap { .. } => None,
            },
            Self::Fixed { offset, .. } => offset.to_timestamp(wall).ok().map(Timestamp::as_second),
            Self::Local | Self::Rules(_) => self.earliest(wall),
        }
    }

    /// The earliest instant whose wall time in this zone is `wall`: each offset the zone
    /// has within a day of it is tried, and kept where the zone has that offset then.
    fn earliest(&self, wall: DateTime) -> Option<i64> {
        const DAY: i64 = 24 * 3600;
        let guess = Offset::UTC.to_timestamp(wall).ok()?.as_second();
        [-DAY, 0, DAY]
            .into_iter()
            .filter_map(|shift| Timestamp::from_second(guess.checked_add(shift)?).ok())
            .map(|near| self.at(near).0)
            .filter_map(|offset| {
                let candidate = offset.to_timestamp(wall).ok()?;
                (self.at(candidate).0 == offset).then(|| candidate.as_second())
            })
            .min()
    }
}

/// A GNU `format` as jiff's strtime is to read it. Each `%Z` is written out as `name`
/// (upper case after `^`, lower case after `#`, as GNU writes a name in capitals), since
/// jiff names a zone known by its offset by the offset. `#` before a day's or a month's
/// name is `^`: GNU writes the other case where it can, upper for a name in mixed case,
/// where jiff swaps each letter's. An `E` or `O` before a conversion is dropped, as the C
/// locale has no other forms. `%Q`, `%f` and `%.f`, which jiff knows and GNU does not,
/// and a `%` that ends the format, are written as they stand, as GNU writes them.
fn gnu_for_jiff(format: &str, name: &str) -> String {
    let literal = |text: &str| text.replace('%', "%%");
    let mut out = String::with_capacity(format.len());
    let mut rest = format;
    while let Some(at) = rest.find('%') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let spec = from.get(1..).unwrap_or_default();
        let flags_end = spec
            .find(|c: char| !matches!(c, '-' | '_' | '0' | '^' | '#' | ':') && !c.is_ascii_digit())
            .unwrap_or(spec.len());
        let (flags, after) = spec.split_at(flags_end);
        let (modifier, after) = match after.strip_prefix(['E', 'O']) {
            Some(stripped) if stripped.starts_with(|c: char| c.is_ascii_alphabetic()) => {
                (after.get(..1).unwrap_or_default(), stripped)
            }
            _ => ("", after),
        };
        let mut chars = after.chars();
        let conversion = chars.next();
        let after_conversion = chars.as_str();
        match conversion {
            Some('Z') => {
                let shown = if flags.contains('^') {
                    name.to_uppercase()
                } else if flags.contains('#') {
                    name.to_lowercase()
                } else {
                    name.to_owned()
                };
                out.push_str(&literal(&shown));
            }
            Some('%') if flags.is_empty() && modifier.is_empty() => out.push_str("%%"),
            Some(c @ ('Q' | 'f' | '.' | '%')) => {
                out.push_str(&literal(&format!("%{flags}{modifier}{c}")));
            }
            Some(c @ ('a' | 'A' | 'b' | 'B' | 'h')) => {
                out.push('%');
                out.push_str(&flags.replace('#', "^"));
                out.push(c);
            }
            Some(c) => {
                out.push('%');
                out.push_str(flags);
                out.push(c);
            }
            None => out.push_str(&literal(&format!("%{flags}{modifier}"))),
        }
        rest = after_conversion;
    }
    out.push_str(rest);
    out
}

/// A wall time from its fields, as MS-DOS times and archives give them; `None` for one
/// no calendar has (month 0, February 30, second 60) or a year beyond 9999 either way.
#[must_use]
pub fn wall_time(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<DateTime> {
    DateTime::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?,
        0,
    )
    .ok()
}

/// The zone the time zone database has under exactly the name `name`.
fn named(name: &str) -> Option<TimeZone> {
    let zone = TimeZone::get(name).ok()?;
    // The database is read without regard to case; `TZ` is not.
    (zone.iana_name() == Some(name)).then_some(zone)
}

/// Windows' own zone, as Cygwin shows it when `TZ` is not set.
mod local {
    use jiff::Timestamp;
    use jiff::tz::Offset;
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation,
        SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx,
    };

    /// Seconds from 1601-01-01, where a `FILETIME` counts from, to 1970-01-01.
    const EPOCH_1601: i64 = 11_644_473_600;
    const TICKS_PER_SECOND: i64 = 10_000_000;

    /// The offset of Windows' zone at `when`, and its name as Cygwin makes it: the
    /// capitals of Windows' name for standard or for daylight time, so "Romance Standard
    /// Time" is `RST`. UTC where Windows cannot say.
    pub(super) fn at(when: Timestamp) -> (Offset, String) {
        let Some((zone, local)) = to_local(when.as_second()) else {
            return (Offset::UTC, String::from("UTC"));
        };
        let offset = local
            .checked_sub(when.as_second())
            .and_then(|seconds| i32::try_from(seconds).ok())
            .and_then(|seconds| Offset::from_seconds(seconds).ok())
            .unwrap_or(Offset::UTC);
        let standard = zone
            .Bias
            .checked_add(zone.StandardBias)
            .and_then(|minutes| minutes.checked_mul(-60));
        let name = if zone.DaylightDate.wMonth == 0 || Some(offset.seconds()) == standard {
            &zone.StandardName
        } else {
            &zone.DaylightName
        };
        (offset, capitals(name))
    }

    /// The upper-case letters of a NUL-terminated name.
    fn capitals(name: &[u16]) -> String {
        let end = name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(name.len());
        char::decode_utf16(name.get(..end).unwrap_or_default().iter().copied())
            .filter_map(Result::ok)
            .filter(|c| c.is_uppercase())
            .collect()
    }

    /// Windows' zone and the Unix seconds of `unix` as its wall time, read as UTC.
    fn to_local(unix: i64) -> Option<(DYNAMIC_TIME_ZONE_INFORMATION, i64)> {
        let ticks = unix
            .checked_add(EPOCH_1601)?
            .checked_mul(TICKS_PER_SECOND)?;
        let ticks = u64::try_from(ticks).ok()?;
        let file_time = FILETIME {
            dwLowDateTime: u32::try_from(ticks & 0xFFFF_FFFF).ok()?,
            dwHighDateTime: u32::try_from(ticks >> 32).ok()?,
        };
        let mut utc = SYSTEMTIME::default();
        // SAFETY: both pointers are to live structures of the types the call takes.
        if unsafe { FileTimeToSystemTime(&raw const file_time, &raw mut utc) } == 0 {
            return None;
        }
        let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
        // SAFETY: the pointer is to a live structure the call fills in.
        if unsafe { GetDynamicTimeZoneInformation(&raw mut zone) } == u32::MAX {
            return None;
        }
        let mut local = SYSTEMTIME::default();
        // SAFETY: the zone and the UTC time are filled in above; `local` receives the
        // wall time.
        if unsafe {
            SystemTimeToTzSpecificLocalTimeEx(&raw const zone, &raw const utc, &raw mut local)
        } == 0
        {
            return None;
        }
        let mut local_file = FILETIME::default();
        // SAFETY: both pointers are to live structures of the types the call takes.
        if unsafe { SystemTimeToFileTime(&raw const local, &raw mut local_file) } == 0 {
            return None;
        }
        let local_ticks =
            (u64::from(local_file.dwHighDateTime) << 32) | u64::from(local_file.dwLowDateTime);
        let seconds = i64::try_from(local_ticks).ok()? / TICKS_PER_SECOND;
        Some((zone, seconds.checked_sub(EPOCH_1601)?))
    }
}

/// A moment to format: its wall time, its offset from UTC, the name `%Z` shows, and its
/// Unix seconds, which `%s` shows.
#[derive(Clone, Copy, Debug)]
pub struct Moment<'a> {
    /// The wall time.
    pub wall: DateTime,
    /// Its offset from UTC, which `%z` shows.
    pub offset: Offset,
    /// The zone's name for it, which `%Z` shows.
    pub name: &'a str,
    /// The Unix seconds, which `%s` shows.
    pub unix: i64,
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `moment` formatted by `format`, as Git Bash's strftime formats it in the C locale.
///
/// A specifier is `%`, then `0` or `+`, then a width, then `E` or `O`, then the
/// conversion. The width and the flags count for `%C`, `%F`, `%G` and `%Y`, as POSIX
/// has it, and are taken and left unused elsewhere. A format with a specifier Git Bash
/// does not know (`%N`, `%-d`, `%:z`, `%Q`, a lone `%`) gives nothing at all.
#[must_use]
pub fn strftime(moment: &Moment<'_>, format: &str) -> String {
    let mut out = String::new();
    if write_format(&mut out, moment, format).is_some() {
        out
    } else {
        String::new()
    }
}

/// One specifier's flag and width.
#[derive(Clone, Copy)]
struct Field {
    plus: bool,
    width: Option<usize>,
}

fn write_format(out: &mut String, moment: &Moment<'_>, format: &str) -> Option<()> {
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let plus = match chars.next_if(|&c| c == '0' || c == '+') {
            Some(flag) => flag == '+',
            None => false,
        };
        let mut width: Option<usize> = None;
        while let Some(digit) = chars.next_if(char::is_ascii_digit) {
            let digit = usize::try_from(digit.to_digit(10)?).ok()?;
            width = Some(width.unwrap_or(0).checked_mul(10)?.checked_add(digit)?);
        }
        let _alternative = chars.next_if(|&c| c == 'E' || c == 'O');
        let conversion = chars.next()?;
        convert(out, moment, conversion, Field { plus, width })?;
    }
    Some(())
}

/// Writes one conversion; `None` for one Git Bash does not know.
fn convert(out: &mut String, moment: &Moment<'_>, conversion: char, field: Field) -> Option<()> {
    let wall = moment.wall;
    let year = i64::from(wall.year());
    let month = wall.month();
    let day = wall.day();
    let hour = wall.hour();
    let hour12 = match hour % 12 {
        0 => 12,
        other => other,
    };
    let weekday = usize::try_from(wall.weekday().to_sunday_zero_offset()).ok()?;
    let year_day = i32::from(wall.day_of_year()) - 1;
    let sunday_zero = i32::try_from(weekday).ok()?;
    let month_index = usize::try_from(month).ok()?.checked_sub(1)?;
    match conversion {
        'a' => out.push_str(WEEKDAYS.get(weekday)?.get(..3)?),
        'A' => out.push_str(WEEKDAYS.get(weekday)?),
        'b' | 'h' => out.push_str(MONTHS.get(month_index)?.get(..3)?),
        'B' => out.push_str(MONTHS.get(month_index)?),
        'c' => write_format(out, moment, "%a %b %e %H:%M:%S %Y")?,
        'C' => write_year(out, year.div_euclid(100), 2, field),
        'd' => write!(out, "{day:02}").ok()?,
        'D' | 'x' => write_format(out, moment, "%m/%d/%y")?,
        'e' => write!(out, "{day:2}").ok()?,
        'F' => {
            let year_field = Field {
                width: field.width.map(|width| width.saturating_sub(6)),
                ..field
            };
            write_year(out, year, 4, year_field);
            write!(out, "-{month:02}-{day:02}").ok()?;
        }
        'g' => write!(out, "{:02}", wall.iso_week_date().year().rem_euclid(100)).ok()?,
        'G' => write_year(out, i64::from(wall.iso_week_date().year()), 4, field),
        'H' => write!(out, "{hour:02}").ok()?,
        'I' => write!(out, "{hour12:02}").ok()?,
        'j' => write!(out, "{:03}", wall.day_of_year()).ok()?,
        'k' => write!(out, "{hour:2}").ok()?,
        'l' => write!(out, "{hour12:2}").ok()?,
        'm' => write!(out, "{month:02}").ok()?,
        'M' => write!(out, "{:02}", wall.minute()).ok()?,
        'n' => out.push('\n'),
        'p' => out.push_str(if hour < 12 { "AM" } else { "PM" }),
        'P' => out.push_str(if hour < 12 { "am" } else { "pm" }),
        'q' => write!(out, "{}", (month + 2) / 3).ok()?,
        'r' => write_format(out, moment, "%I:%M:%S %p")?,
        'R' => write_format(out, moment, "%H:%M")?,
        's' => write!(out, "{}", moment.unix).ok()?,
        'S' => write!(out, "{:02}", wall.second()).ok()?,
        't' => out.push('\t'),
        'T' | 'X' => write_format(out, moment, "%H:%M:%S")?,
        'u' => write!(out, "{}", wall.weekday().to_monday_one_offset()).ok()?,
        'U' => write!(out, "{:02}", (year_day + 7 - sunday_zero) / 7).ok()?,
        'v' => write_format(out, moment, "%e-%b-%Y")?,
        'V' => write!(out, "{:02}", wall.iso_week_date().week()).ok()?,
        'w' => write!(out, "{weekday}").ok()?,
        'W' => write!(out, "{:02}", (year_day + 7 - (sunday_zero + 6) % 7) / 7).ok()?,
        'y' => write!(out, "{:02}", year.rem_euclid(100)).ok()?,
        'Y' => write_year(out, year, 4, field),
        'z' => {
            let seconds = moment.offset.seconds();
            let sign = if seconds < 0 { '-' } else { '+' };
            let seconds = seconds.unsigned_abs();
            write!(out, "{sign}{:02}{:02}", seconds / 3600, seconds / 60 % 60).ok()?;
        }
        'Z' => out.push_str(moment.name),
        '%' => out.push('%'),
        _ => return None,
    }
    Some(())
}

/// A year, or a century, as `%Y`, `%G` and `%C` write it: zero-padded to the width, or
/// to `digits` without one; `+` only for a value with more digits than that.
fn write_year(out: &mut String, value: i64, digits: u32, field: Field) {
    let magnitude = value.unsigned_abs();
    let sign = if value < 0 {
        "-"
    } else if field.plus && magnitude >= 10u64.pow(digits) {
        "+"
    } else {
        ""
    };
    let default = usize::try_from(digits).unwrap_or(4);
    let pad = field.width.unwrap_or(default).saturating_sub(sign.len());
    let _ = write!(out, "{sign}{magnitude:0pad$}");
}

/// A POSIX `TZ` with daylight-saving time.
///
/// `EST5EDT,M3.2.0,M11.1.0` is standard time `EST`, five hours west of Greenwich, and
/// daylight time `EDT` an hour ahead of it from the second Sunday of March at 02:00
/// standard time to the first Sunday of November at 02:00 daylight time. A daylight name
/// with no rules after it gets the United States' rules, as glibc gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    standard: Period,
    daylight: Period,
    /// When daylight time starts, read in standard time.
    start: Change,
    /// When it ends, read in daylight time.
    end: Change,
}

/// Standard or daylight time: its name, for `%Z`, and its offset.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Period {
    name: String,
    offset: Offset,
}

/// A change of the clocks: a day of the year, and a time of that day in seconds after
/// its midnight, which may fall before it or after the next midnight (`/-1`, `/26`), up
/// to a week either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    day: Day,
    seconds: i32,
}

/// A day of the year, as a rule names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Day {
    /// `Jn`: the n-th day of the year, 1 to 365, February 29 never counted, so that a day
    /// after it keeps its number in a leap year.
    Julian(u16),
    /// `n`: the n-th day of the year, 0 to 365, February 29 counted.
    Ordinal(u16),
    /// `Mm.w.d`: the d-th day of the week (0 is Sunday) of the w-th week of month m,
    /// week 5 the last such day of the month.
    Weekday { month: u8, week: u8, weekday: u8 },
}

/// The United States' rules since 2007, for a daylight name without rules: the second
/// Sunday of March to the first Sunday of November, at 02:00.
const DEFAULT_START: Change = Change {
    day: Day::Weekday {
        month: 3,
        week: 2,
        weekday: 0,
    },
    seconds: 2 * 3600,
};
const DEFAULT_END: Change = Change {
    day: Day::Weekday {
        month: 11,
        week: 1,
        weekday: 0,
    },
    seconds: 2 * 3600,
};

impl Rules {
    /// The period `when` falls in.
    fn period_at(&self, when: Timestamp) -> &Period {
        // The changes of the year `when` falls in, read in standard time: the hours a
        // new year is ahead or behind in the other periods never hold a change.
        let year = self.standard.offset.to_datetime(when).year();
        let (Some(start), Some(end)) = (
            self.start.at(year, self.standard.offset),
            self.end.at(year, self.daylight.offset),
        ) else {
            return &self.standard;
        };
        let daylight = if start <= end {
            start <= when && when < end
        } else {
            // South of the equator daylight time spans the new year.
            !(end <= when && when < start)
        };
        if daylight {
            &self.daylight
        } else {
            &self.standard
        }
    }
}

impl Change {
    /// The instant of this change in `year`, its time read in the period of `offset`.
    fn at(self, year: i16, offset: Offset) -> Option<Timestamp> {
        let midnight = self.day.date(year)?.to_datetime(Time::midnight());
        let local = Offset::UTC.to_timestamp(midnight).ok()?.as_second();
        let unix = local
            .checked_add(i64::from(self.seconds))?
            .checked_sub(i64::from(offset.seconds()))?;
        Timestamp::from_second(unix).ok()
    }
}

impl Day {
    /// The date this day is in `year`.
    fn date(self, year: i16) -> Option<Date> {
        let first = Date::new(year, 1, 1).ok()?;
        let plus = |date: Date, days: i64| {
            date.checked_add(jiff::Span::new().try_days(days).ok()?)
                .ok()
        };
        match self {
            Self::Julian(day) => {
                let past_february_29 = i64::from(first.in_leap_year() && day >= 60);
                plus(first, i64::from(day.saturating_sub(1)) + past_february_29)
            }
            Self::Ordinal(day) => plus(first, i64::from(day)),
            Self::Weekday {
                month,
                week,
                weekday,
            } => {
                let first_of_month = Date::new(year, i8::try_from(month).ok()?, 1).ok()?;
                let ahead = (i64::from(weekday) + 7
                    - i64::from(first_of_month.weekday().to_sunday_zero_offset()))
                    % 7;
                let weeks = i64::from(week.saturating_sub(1));
                let date = plus(first_of_month, ahead + 7 * weeks)?;
                // Week 5 is the last such day of the month, which a shorter month has in
                // its fourth week.
                if date.month() == first_of_month.month() {
                    Some(date)
                } else {
                    plus(date, -7)
                }
            }
        }
    }
}

/// A POSIX `TZ`: a name of three or more letters, or anything in `<…>`, and an offset
/// (`JST-9`, `UTC0`, `<+0330>-3:30`); after it, a daylight-saving name, its offset if
/// not an hour ahead, and the rules the clocks change by (`EST5EDT,M3.2.0,M11.1.0`).
/// `None` where it is not one.
fn posix(tz: &str) -> Option<Zone> {
    let (standard_name, rest) = zone_name(tz)?;
    let (standard_seconds, rest) = offset(rest, 24 * 3600)?;
    // West of Greenwich is positive in `TZ`, east in an offset.
    let standard = Period {
        name: standard_name,
        offset: Offset::from_seconds(-standard_seconds).ok()?,
    };
    if rest.is_empty() {
        return Some(Zone::Fixed {
            name: standard.name,
            offset: standard.offset,
        });
    }
    let (daylight_name, rest) = zone_name(rest)?;
    let (daylight_seconds, rest) = match offset(rest, 24 * 3600) {
        Some(given) => given,
        None => (standard_seconds - 3600, rest),
    };
    let daylight = Period {
        name: daylight_name,
        offset: Offset::from_seconds(-daylight_seconds).ok()?,
    };
    let (start, end) = match rest.strip_prefix(',') {
        None if rest.is_empty() => (DEFAULT_START, DEFAULT_END),
        None => return None,
        Some(rules) => {
            let (start, rules) = change(rules)?;
            let (end, rules) = change(rules.strip_prefix(',')?)?;
            if !rules.is_empty() {
                return None;
            }
            (start, end)
        }
    };
    Some(Zone::Rules(Rules {
        standard,
        daylight,
        start,
        end,
    }))
}

/// The name `tz` starts with, and what follows: three or more letters, or what stands in
/// `<…>`, where digits and signs are allowed too (`<+0330>`).
fn zone_name(tz: &str) -> Option<(String, &str)> {
    if let Some(quoted) = tz.strip_prefix('<') {
        let end = quoted.find('>')?;
        let (name, rest) = quoted.split_at_checked(end)?;
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '+' || c == '-';
        if name.len() < 3 || !name.chars().all(allowed) {
            return None;
        }
        return Some((name.to_owned(), rest.get(1..)?));
    }
    let end = tz
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(tz.len());
    if end < 3 {
        return None;
    }
    let (name, rest) = tz.split_at_checked(end)?;
    Some((name.to_owned(), rest))
}

/// The `[+|-]hh[:mm[:ss]]` `text` starts with, in seconds, and what follows; `None` when
/// there is none, or it is beyond `limit` seconds either way.
fn offset(text: &str, limit: i32) -> Option<(i32, &str)> {
    let (sign, digits) = match text.as_bytes().first() {
        Some(b'-') => (-1, text.get(1..)?),
        Some(b'+') => (1, text.get(1..)?),
        _ => (1, text),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit() && c != ':')
        .unwrap_or(digits.len());
    let (fields, rest) = digits.split_at_checked(end)?;
    if fields.is_empty() || fields.starts_with(':') || fields.ends_with(':') {
        return None;
    }
    let mut seconds = 0i32;
    let mut parts = fields.split(':');
    for (unit, part) in [3600i32, 60, 1].into_iter().zip(parts.by_ref()) {
        seconds = seconds.checked_add(unit.checked_mul(part.parse::<i32>().ok()?)?)?;
    }
    if parts.next().is_some() || seconds > limit {
        return None;
    }
    Some((sign * seconds, rest))
}

/// The change `text` starts with, `Jn`, `n` or `Mm.w.d` with `/time` after it or 02:00
/// without, and what follows. A time may be negative or beyond a day, up to 167 hours
/// either way, as glibc and Cygwin read it.
fn change(text: &str) -> Option<(Change, &str)> {
    let (day, rest) = if let Some(julian) = text.strip_prefix('J') {
        let (day, rest) = number(julian)?;
        if !(1..=365).contains(&day) {
            return None;
        }
        (Day::Julian(day), rest)
    } else if let Some(fields) = text.strip_prefix('M') {
        let (month, rest) = number(fields)?;
        let (week, rest) = number(rest.strip_prefix('.')?)?;
        let (weekday, rest) = number(rest.strip_prefix('.')?)?;
        if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
            return None;
        }
        let day = Day::Weekday {
            month: u8::try_from(month).ok()?,
            week: u8::try_from(week).ok()?,
            weekday: u8::try_from(weekday).ok()?,
        };
        (day, rest)
    } else {
        let (day, rest) = number(text)?;
        if day > 365 {
            return None;
        }
        (Day::Ordinal(day), rest)
    };
    let (seconds, rest) = match rest.strip_prefix('/') {
        Some(time) => offset(time, 167 * 3600)?,
        None => (2 * 3600, rest),
    };
    Some((Change { day, seconds }, rest))
}

/// The decimal number `text` starts with, and what follows.
fn number(text: &str) -> Option<(u16, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, rest) = text.split_at_checked(end)?;
    Some((digits.parse().ok()?, rest))
}

#[cfg(test)]
mod tests {
    use super::Zone;

    #[test]
    fn specifiers_as_git_bash_formats_them() {
        // Git Bash 5.3: `TZ=JST-9 printf '[%(FORMAT)T]' 1700000000`, each format alone.
        let zone = Zone::from_tz(Some("JST-9"));
        let when = jiff::Timestamp::from_second(1_700_000_000).unwrap();
        for (format, git_bash) in [
            ("%c", "Wed Nov 15 07:13:20 2023"),
            ("%x", "11/15/23"),
            ("%X", "07:13:20"),
            ("%r", "07:13:20 AM"),
            ("%q", "4"),
            ("%C", "20"),
            ("%P", "am"),
            ("%k", " 7"),
            ("%l", " 7"),
            ("%s", "1700000000"),
            ("%0e", "15"),
            ("%Z", "JST"),
            ("%z", "+0900"),
            ("%G", "2023"),
            ("%g", "23"),
            ("%V", "46"),
            ("%U", "46"),
            ("%W", "46"),
            ("%u", "3"),
            ("%w", "3"),
            ("%j", "319"),
            ("%h", "Nov"),
            ("%D", "11/15/23"),
            ("%F", "2023-11-15"),
            ("%R", "07:13"),
            ("%T", "07:13:20"),
            ("%n", "\n"),
            ("%t", "\t"),
            ("%Ec", "Wed Nov 15 07:13:20 2023"),
            ("%EY", "2023"),
            ("%Od", "15"),
            ("%10Y", "0000002023"),
            ("%v", "15-Nov-2023"),
            ("%%", "%"),
            ("%A %a %B %b", "Wednesday Wed November Nov"),
            ("%H %I %M %S %m %d %y %Y %p", "07 07 13 20 11 15 23 2023 AM"),
            // Widths and flags count for %C, %F, %G and %Y only.
            ("%5d", "15"),
            ("%05d", "15"),
            ("%+5Y", "02023"),
            ("%3H", "07"),
            ("%10a", "Wed"),
            ("%012F", "002023-11-15"),
            ("%+4C", "0020"),
            ("%4C", "0020"),
            ("%+6G", "002023"),
            ("%3e", "15"),
            ("%5j", "319"),
            ("%5s", "1700000000"),
            ("%5z", "+0900"),
            ("%5Z", "JST"),
            ("%08T", "07:13:20"),
            ("%3%", "%"),
            ("%5EY", "02023"),
            ("%+Y", "2023"),
            ("%0Y", "2023"),
            ("%Ex", "11/15/23"),
            ("%EX", "07:13:20"),
            ("%Oy", "23"),
            ("%OB", "November"),
            // What Git Bash does not know gives nothing at all.
            ("%+", ""),
            ("%N", ""),
            ("%f", ""),
            ("%3f", ""),
            ("%.f", ""),
            ("%Q", ""),
            ("a%Qb", ""),
            ("%-d", ""),
            ("%_d", ""),
            ("%_5d", ""),
            ("%^a", ""),
            ("%#Z", ""),
            ("%#b", ""),
            ("%:z", ""),
            ("%::z", ""),
            ("%-5d", ""),
            ("%E5Y", ""),
            ("%E", ""),
            ("%O", ""),
            ("%i", ""),
            ("%J", ""),
            ("%K", ""),
            ("%L", ""),
            ("%o", ""),
            ("x%", ""),
            ("%", ""),
            ("%5", ""),
            ("%-", ""),
        ] {
            assert_eq!(zone.format(when, format), git_bash, "{format}");
        }
    }

    #[test]
    fn gnu_specifiers_as_git_bashs_ls_formats_them() {
        // Git Bash's GNU ls 8.32: `TZ=JST-9 ls -l --time-style=+FORMAT`, a file whose
        // time is 1700000000.1234567.
        let zone = Zone::from_tz(Some("JST-9"));
        let when = jiff::Timestamp::new(1_700_000_000, 123_456_700).unwrap();
        for (format, git_bash) in [
            ("%N", "123456700"),
            ("%3N", "123"),
            ("%-d", "15"),
            ("%_d", "15"),
            ("%5d", "00015"),
            ("%_5d", "   15"),
            ("%-5d", "15"),
            ("%^b", "NOV"),
            ("%^a", "WED"),
            ("%#Z", "jst"),
            ("%^Z", "JST"),
            ("%Z", "JST"),
            ("%z", "+0900"),
            ("%:z", "+09:00"),
            ("%::z", "+09:00:00"),
            ("%:::z", "+09"),
            ("%c", "Wed Nov 15 07:13:20 2023"),
            ("%x", "11/15/23"),
            ("%X", "07:13:20"),
            ("%r", "07:13:20 AM"),
            ("%Q", "%Q"),
            ("%J", "%J"),
            ("%+", "%+"),
            ("%f", "%f"),
            ("%.f", "%.f"),
            ("%s", "1700000000"),
            ("%P", "am"),
            ("%k", " 7"),
            ("%e", "15"),
            ("%0e", "15"),
            ("%-e", "15"),
            ("%10Y", "0000002023"),
            ("%-H", "7"),
            ("%q", "4"),
            ("%C", "20"),
            ("%G", "2023"),
            ("%V", "46"),
            ("%%", "%"),
            ("x%", "x%"),
            ("%", "%"),
            ("%E", "%E"),
            ("%Ec", "Wed Nov 15 07:13:20 2023"),
            ("%Oy", "23"),
            ("%#b", "NOV"),
            ("%#p", "am"),
            ("%^p", "AM"),
            (
                "%Y-%m-%d %H:%M:%S.%N %z",
                "2023-11-15 07:13:20.123456700 +0900",
            ),
        ] {
            assert_eq!(zone.format_gnu(when, format), git_bash, "{format}");
        }
    }

    #[test]
    fn tz_names_a_zone_as_bash_reads_it() {
        let when = jiff::Timestamp::from_second(1_700_000_000).unwrap();
        let show = |tz: &str| Zone::from_tz(Some(tz)).format(when, "%Y-%m-%d %H:%M %Z");
        assert_eq!(show("UTC"), "2023-11-14 22:13 UTC");
        assert_eq!(show("UTC0"), "2023-11-14 22:13 UTC");
        assert_eq!(show("JST-9"), "2023-11-15 07:13 JST");
        assert_eq!(show("XYZ+3:30"), "2023-11-14 18:43 XYZ");
        assert_eq!(show("<+0330>-3:30"), "2023-11-15 01:43 +0330");
        assert_eq!(show("Europe/Brussels"), "2023-11-14 23:13 CET");
        assert_eq!(show(":Asia/Tokyo"), "2023-11-15 07:13 JST");
        // An unknown name, or none, is UTC; so is a name too short, or a quoted one with
        // a character a name may not hold, or an offset beyond a day.
        assert_eq!(show("Nowhere/Land"), "2023-11-14 22:13 UTC");
        assert_eq!(show(""), "2023-11-14 22:13 UTC");
        assert_eq!(show("XY-9"), "2023-11-14 22:13 UTC");
        assert_eq!(show("<X Y>-9"), "2023-11-14 22:13 UTC");
        assert_eq!(show("XYZ-25"), "2023-11-14 22:13 UTC");
        // A database name in the wrong case is not that zone: `TZ` is read as written.
        assert_eq!(show("europe/brussels"), "2023-11-14 22:13 UTC");
        // `%%Z` is a literal `%Z`.
        assert_eq!(
            Zone::from_tz(Some("JST-9")).format(when, "%%Z %Z"),
            "%Z JST"
        );
    }

    /// `when`, a UTC time, shown in the zone `tz` names, as Git Bash 5.3's `date` shows
    /// it (`+%F %T %Z %z`), where it reads a POSIX `TZ` with Cygwin's rules.
    fn show(tz: &str, when: &str) -> String {
        let when = when.parse::<jiff::Timestamp>().unwrap();
        Zone::from_tz(Some(tz)).format(when, "%F %T %Z %z")
    }

    #[test]
    fn tz_rules_change_the_clocks_as_git_bash_does() {
        // The United States, at 02:00: the second Sunday of March to the first of November.
        let us = "EST5EDT,M3.2.0,M11.1.0";
        assert_eq!(
            show(us, "2026-01-15T12:00:00Z"),
            "2026-01-15 07:00:00 EST -0500"
        );
        assert_eq!(
            show(us, "2026-07-15T12:00:00Z"),
            "2026-07-15 08:00:00 EDT -0400"
        );
        assert_eq!(
            show(us, "2026-03-08T06:59:59Z"),
            "2026-03-08 01:59:59 EST -0500"
        );
        assert_eq!(
            show(us, "2026-03-08T07:00:00Z"),
            "2026-03-08 03:00:00 EDT -0400"
        );
        assert_eq!(
            show(us, "2026-11-01T05:59:59Z"),
            "2026-11-01 01:59:59 EDT -0400"
        );
        assert_eq!(
            show(us, "2026-11-01T06:00:00Z"),
            "2026-11-01 01:00:00 EST -0500"
        );
        // The same, spelled out, and with the changes at 03:00 and 01:00.
        let spelled = "EST5EDT,M3.2.0/2,M11.1.0/2";
        assert_eq!(
            show(spelled, "2026-03-08T07:00:00Z"),
            "2026-03-08 03:00:00 EDT -0400"
        );
        let other_hours = "EST5EDT,M3.2.0/3,M11.1.0/1";
        assert_eq!(
            show(other_hours, "2026-03-08T07:59:59Z"),
            "2026-03-08 02:59:59 EST -0500"
        );
        assert_eq!(
            show(other_hours, "2026-03-08T08:00:00Z"),
            "2026-03-08 04:00:00 EDT -0400"
        );
        assert_eq!(
            show(other_hours, "2026-11-01T05:59:59Z"),
            "2026-11-01 00:59:59 EST -0500"
        );
    }

    #[test]
    fn tz_rules_name_a_day_of_the_year_as_git_bash_does() {
        // Europe: the last Sundays of March and October, at 01:00 UTC.
        let eu = "CET-1CEST,M3.5.0,M10.5.0/3";
        assert_eq!(
            show(eu, "2026-03-29T00:59:59Z"),
            "2026-03-29 01:59:59 CET +0100"
        );
        assert_eq!(
            show(eu, "2026-03-29T01:00:00Z"),
            "2026-03-29 03:00:00 CEST +0200"
        );
        assert_eq!(
            show(eu, "2026-10-25T00:59:59Z"),
            "2026-10-25 02:59:59 CEST +0200"
        );
        assert_eq!(
            show(eu, "2026-10-25T01:00:00Z"),
            "2026-10-25 02:00:00 CET +0100"
        );
        // Days of the year: `J60` is March 1 whatever the year, `59` is in one that is
        // not a leap year.
        for days in ["EST5EDT,J60/2,J300/2", "EST5EDT,59,299"] {
            assert_eq!(
                show(days, "2026-03-01T06:59:59Z"),
                "2026-03-01 01:59:59 EST -0500"
            );
            assert_eq!(
                show(days, "2026-03-01T07:00:00Z"),
                "2026-03-01 03:00:00 EDT -0400"
            );
            assert_eq!(
                show(days, "2026-10-27T05:59:59Z"),
                "2026-10-27 01:59:59 EDT -0400"
            );
            assert_eq!(
                show(days, "2026-10-27T06:00:00Z"),
                "2026-10-27 01:00:00 EST -0500"
            );
        }
        // In a leap year, `59` is February 29 and `J60` still March 1.
        assert_eq!(
            show("EST5EDT,J60/2,J300/2", "2028-02-29T07:00:00Z"),
            "2028-02-29 02:00:00 EST -0500"
        );
        assert_eq!(
            show("EST5EDT,J60/2,J300/2", "2028-03-01T07:00:00Z"),
            "2028-03-01 03:00:00 EDT -0400"
        );
        assert_eq!(
            show("EST5EDT,59,299", "2028-02-29T07:00:00Z"),
            "2028-02-29 03:00:00 EDT -0400"
        );
    }

    #[test]
    fn tz_rules_south_of_the_equator_quoted_and_at_odd_hours_as_git_bash_does() {
        // South of the equator, daylight time spans the new year.
        let nz = "NZST-12NZDT,M9.5.0,M4.1.0/3";
        assert_eq!(
            show(nz, "2026-01-15T12:00:00Z"),
            "2026-01-16 01:00:00 NZDT +1300"
        );
        assert_eq!(
            show(nz, "2026-07-15T12:00:00Z"),
            "2026-07-16 00:00:00 NZST +1200"
        );
        assert_eq!(
            show(nz, "2026-04-04T13:59:59Z"),
            "2026-04-05 02:59:59 NZDT +1300"
        );
        assert_eq!(
            show(nz, "2026-04-04T14:00:00Z"),
            "2026-04-05 02:00:00 NZST +1200"
        );
        assert_eq!(
            show(nz, "2026-09-26T13:59:59Z"),
            "2026-09-27 01:59:59 NZST +1200"
        );
        assert_eq!(
            show(nz, "2026-09-26T14:00:00Z"),
            "2026-09-27 03:00:00 NZDT +1300"
        );
        // Quoted names, and times before midnight.
        let south = "<-03>3<-02>,M3.5.0/-2,M10.5.0/-1";
        assert_eq!(
            show(south, "2026-01-15T12:00:00Z"),
            "2026-01-15 09:00:00 -03 -0300"
        );
        assert_eq!(
            show(south, "2026-07-15T12:00:00Z"),
            "2026-07-15 10:00:00 -02 -0200"
        );
        assert_eq!(
            show(south, "2026-03-29T00:59:59Z"),
            "2026-03-28 21:59:59 -03 -0300"
        );
        assert_eq!(
            show(south, "2026-03-29T01:00:00Z"),
            "2026-03-28 23:00:00 -02 -0200"
        );
        assert_eq!(
            show(south, "2026-10-25T00:59:59Z"),
            "2026-10-24 22:59:59 -02 -0200"
        );
        assert_eq!(
            show(south, "2026-10-25T01:00:00Z"),
            "2026-10-24 22:00:00 -03 -0300"
        );
        // A daylight offset of its own, and a change beyond midnight or a week on.
        let half = "EST5EDT4:30,M3.2.0,M11.1.0";
        assert_eq!(
            show(half, "2026-07-15T12:00:00Z"),
            "2026-07-15 07:30:00 EDT -0430"
        );
        assert_eq!(
            show(half, "2026-03-08T07:00:00Z"),
            "2026-03-08 02:30:00 EDT -0430"
        );
        assert_eq!(
            show(half, "2026-11-01T06:00:00Z"),
            "2026-11-01 01:30:00 EDT -0430"
        );
        assert_eq!(
            show(half, "2026-11-01T06:59:59Z"),
            "2026-11-01 01:59:59 EST -0500"
        );
        let late = "EST5EDT,M3.2.0/26,M11.1.0/26";
        assert_eq!(
            show(late, "2026-03-08T08:00:00Z"),
            "2026-03-08 03:00:00 EST -0500"
        );
        assert_eq!(
            show(late, "2026-03-09T07:00:00Z"),
            "2026-03-09 03:00:00 EDT -0400"
        );
        assert_eq!(
            show(late, "2026-11-01T07:00:00Z"),
            "2026-11-01 03:00:00 EDT -0400"
        );
        let week_on = "EST5EDT,M3.2.0/167,M11.1.0";
        assert_eq!(
            show(week_on, "2026-03-08T08:00:00Z"),
            "2026-03-08 03:00:00 EST -0500"
        );
        assert_eq!(
            show(week_on, "2026-03-15T04:00:00Z"),
            "2026-03-15 00:00:00 EDT -0400"
        );
    }

    #[test]
    fn tz_rules_inverted_with_any_names_by_default_or_bad_as_git_bash_does() {
        // Ireland's winter is the daylight-saving part, an hour behind.
        let ireland = "IST-1GMT0,M10.5.0,M3.5.0/1";
        assert_eq!(
            show(ireland, "2026-01-15T12:00:00Z"),
            "2026-01-15 12:00:00 GMT +0000"
        );
        assert_eq!(
            show(ireland, "2026-07-15T12:00:00Z"),
            "2026-07-15 13:00:00 IST +0100"
        );
        // Any names; and without rules, the United States' at 02:00.
        let made_up = "XYZ3ABC,M3.2.0,M11.1.0";
        assert_eq!(
            show(made_up, "2026-01-15T12:00:00Z"),
            "2026-01-15 09:00:00 XYZ -0300"
        );
        assert_eq!(
            show(made_up, "2026-07-15T12:00:00Z"),
            "2026-07-15 10:00:00 ABC -0200"
        );
        assert_eq!(
            show("XYZ3ABC", "2026-07-15T12:00:00Z"),
            "2026-07-15 10:00:00 ABC -0200"
        );
        assert_eq!(
            show("XYZ3ABC", "2026-03-08T07:00:00Z"),
            "2026-03-08 05:00:00 ABC -0200"
        );
        // Rules that are not ones are no zone at all, UTC.
        for bad in [
            "EST5EDT,M13.1.0,M11.1.0",
            "EST5EDT,M3.2.0",
            "EST5EDT,J0,J300",
            "EST5EDT,M3.2.0/168,M11.1.0",
            "EST5EDT,M3.2.0,M11.1.0,",
        ] {
            assert_eq!(
                show(bad, "2026-07-15T12:00:00Z"),
                "2026-07-15 12:00:00 UTC +0000",
                "{bad}"
            );
        }
    }

    #[test]
    fn a_wall_time_is_the_earlier_of_two_and_none_in_the_skipped_hour() {
        let wall = |text: &str| text.parse::<jiff::civil::DateTime>().unwrap();
        for tz in ["EST5EDT,M3.2.0,M11.1.0", "America/New_York"] {
            let us = Zone::from_tz(Some(tz));
            assert_eq!(
                us.local_to_unix(wall("2026-07-15T08:00:00")),
                Some(1_784_116_800),
                "{tz}"
            );
            assert_eq!(
                us.local_to_unix(wall("2026-11-01T01:30:00")),
                Some(1_793_511_000),
                "{tz}"
            );
            assert_eq!(us.local_to_unix(wall("2026-03-08T02:30:00")), None, "{tz}");
            let when = jiff::Timestamp::from_second(1_784_116_800).unwrap();
            assert_eq!(us.to_local(when), wall("2026-07-15T08:00:00"), "{tz}");
        }
        let fixed = Zone::from_tz(Some("JST-9"));
        assert_eq!(
            fixed.local_to_unix(wall("2023-11-15T07:13:20")),
            Some(1_700_000_000)
        );
    }

    #[test]
    fn windows_own_zone_is_named_as_cygwin_names_it() {
        // Whatever this machine's zone, the wall time and the offset agree, the name is
        // the capitals of Windows' name for it, and a wall time comes back.
        let zone = Zone::Local;
        let when = jiff::Timestamp::from_second(1_700_000_000).unwrap();
        let (offset, name) = zone.at(when);
        assert!(
            !name.is_empty() && name.chars().all(char::is_uppercase),
            "{name}"
        );
        assert_eq!(zone.to_local(when), offset.to_datetime(when));
        assert_eq!(zone.local_to_unix(zone.to_local(when)), Some(1_700_000_000));
    }
}
