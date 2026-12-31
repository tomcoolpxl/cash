//! gawk's time functions, `strftime`, `mktime` and `systime`, in the zone cash's `date`
//! and `printf '%(...)T'` show times in (`cash_win32::zone`).

use std::sync::LazyLock;
use std::time::SystemTime;

use cash_win32::zone::Zone;
use jiff::Timestamp;
use jiff::tz::Offset;

/// `strftime`'s format when it is given none: what `date` writes.
pub(crate) const DEFAULT_FORMAT: &str = "%a %b %e %H:%M:%S %Z %Y";

const DAY: i64 = 24 * 3600;

/// UTC for `strftime`'s third argument, named as C's `gmtime` names it.
static UTC: LazyLock<Zone> = LazyLock::new(|| Zone::Fixed {
    name: String::from("GMT"),
    offset: Offset::UTC,
});

pub(crate) fn utc() -> &'static Zone {
    &UTC
}

/// The zone a value of TZ names, with that value.
pub(crate) struct NamedZone {
    pub(crate) tz: Option<String>,
    pub(crate) zone: Zone,
}

impl NamedZone {
    pub(crate) fn new(tz: Option<String>) -> Self {
        Self {
            zone: Zone::from_tz(tz.as_deref()),
            tz,
        }
    }
}

/// `systime()`: the seconds since 1970 began.
pub(crate) fn now() -> i64 {
    Timestamp::try_from(SystemTime::now()).map_or(0, Timestamp::as_second)
}

/// `format` with its specifiers replaced for the time `when` in `zone`: empty for a time
/// beyond the year 9999 either way, and for a format with a specifier C does not know.
pub(crate) fn strftime(format: &str, when: i64, zone: &Zone) -> String {
    // A C string ends at a NUL.
    let format = format.split('\0').next().unwrap_or_default();
    Timestamp::from_second(when).map_or_else(|_| String::new(), |when| zone.format(when, format))
}

/// `mktime(date)`: the seconds since 1970 of `date`, `YYYY MM DD HH MM SS [DST]`, in `zone`,
/// or in UTC without one; `None` when it is not a date. A field out of its range runs over
/// into the next, as in C: hour 25 is 1 o'clock on the next day.
pub(crate) fn mktime(date: &str, zone: Option<&Zone>) -> Option<i64> {
    let mut rest = date;
    let mut field = || {
        let (value, after) = leading_integer(rest)?;
        rest = after;
        Some(value)
    };
    // C's are 32 bits, and gawk's numbers are cut to them.
    let year = i64::from(i32::try_from(field()?).ok()?);
    let mut field_of_32_bits = || field().map(|value| i64::from(value as i32));
    let month = field_of_32_bits()? - 1;
    let day = field_of_32_bits()?;
    let hour = field_of_32_bits()?;
    let minute = field_of_32_bits()?;
    let second = field_of_32_bits()?;
    let daylight = field_of_32_bits().unwrap_or(-1);

    let days = days_from_civil(year + month.div_euclid(12), month.rem_euclid(12) + 1) + day - 1;
    let wall = days * DAY + hour * 3600 + minute * 60 + second;
    match zone {
        None => Some(wall),
        Some(zone) if daylight < 0 => Some(local_to_unix(zone, wall)),
        Some(zone) => {
            // Told which of the zone's two clocks the date is of. Each is found in the year
            // around it, as the zone may be on the other one at the date itself.
            let offsets = (-6..=6).map(|month| offset_at(zone, wall + month * 30 * DAY));
            let (standard, summer) = offsets.fold((i64::MAX, i64::MIN), |(low, high), offset| {
                (low.min(offset), high.max(offset))
            });
            match daylight {
                0 => Some(wall - standard),
                // A zone without daylight saving time has no such date.
                _ if standard == summer => None,
                _ => Some(wall - summer),
            }
        }
    }
}

/// The time at which the clocks of `zone` show `wall`, a wall time in seconds: the earlier
/// of two when they were put back, and one they skipped as if they were not yet put forward.
fn local_to_unix(zone: &Zone, wall: i64) -> i64 {
    [-DAY, 0, DAY]
        .into_iter()
        .map(|shift| offset_at(zone, wall + shift))
        .filter(|&offset| offset_at(zone, wall - offset) == offset)
        .map(|offset| wall - offset)
        .min()
        .unwrap_or_else(|| wall - offset_at(zone, wall - DAY))
}

/// The seconds `zone` is ahead of UTC at `when`; far off, those of the last time known.
fn offset_at(zone: &Zone, when: i64) -> i64 {
    let last = if when < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    };
    let when = Timestamp::from_second(when).unwrap_or(last);
    i64::from(zone.at(when).0.seconds())
}

/// The days from 1970 to the first of `month` (from 1) of `year`, in the calendar used
/// today, for years before it was made too.
fn days_from_civil(year: i64, month: i64) -> i64 {
    // Counted in years that begin in March, so that the leap day is the last of its year.
    let year = if month <= 2 { year - 1 } else { year };
    let month = (month + 9) % 12;
    let leap_days = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    // From March of the year 0 to 1970 there are 719468 days.
    year * 365 + leap_days + (153 * month + 2) / 5 - 719_468
}

/// The integer at the start of `text`, after white space, and what follows it; one too
/// large is the largest.
fn leading_integer(text: &str) -> Option<(i64, &str)> {
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, rest) = digits.split_at_checked(count)?;
    if digits.is_empty() {
        return None;
    }
    let size: i64 = digits.parse().unwrap_or(i64::MAX);
    let value = if text.starts_with('-') { -size } else { size };
    Some((value, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_counted_from_1970_either_way() {
        assert_eq!(days_from_civil(1970, 1), 0);
        assert_eq!(days_from_civil(2000, 3), 11_017);
        assert_eq!(days_from_civil(1969, 12), -31);
        assert_eq!(days_from_civil(0, 3), -719_468);
    }

    #[test]
    fn a_time_zone_is_utc_without_one() {
        assert_eq!(mktime("1970 1 1 0 0 0", None), Some(0));
        assert_eq!(mktime("1970 1 1 0 0", None), None);
    }
}
