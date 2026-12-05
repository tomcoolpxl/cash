//! Times in the zone the shell's `TZ` names, and the time the shell started.
//!
//! A prompt's `\D{…}`, `printf`'s `%(…)T` and `HISTTIMEFORMAT` format times with
//! strftime's specifiers. The zones and the formatting are `cash_win32::zone`'s, which
//! `diff`'s headers share.

use std::sync::OnceLock;
use std::time::SystemTime;

pub use cash_win32::zone::{Moment, Rules, Zone, strftime, wall_time};

use crate::{Shell, extensions};

/// The zone of `shell`'s exported `TZ`, else Windows' own.
#[must_use]
pub fn zone_of_shell(shell: &Shell<impl extensions::ShellExtensions>) -> Zone {
    let tz = shell
        .env()
        .get("TZ")
        .filter(|(_, var)| var.is_exported())
        .map(|(_, var)| var.value().to_cow_str(shell).into_owned());
    Zone::from_tz(tz.as_deref())
}

static STARTED: OnceLock<SystemTime> = OnceLock::new();

/// When the shell started: when its first `Shell` was built. `printf`'s `%(…)T` formats
/// it for the argument `-2`, as Bash does.
pub fn shell_started() -> SystemTime {
    *STARTED.get_or_init(SystemTime::now)
}
