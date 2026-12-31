//! Win32 semantics layer for cash.
//!
//! This crate holds the parts of cash that Windows makes genuinely different from
//! POSIX: process containment, signals, path canonicalisation and console handling.
//!
//! It deliberately lives *outside* `vendor/brush`. Writing this code directly into the
//! vendored fork would make every file of it permanent divergence; keeping it in its own
//! crate means the fork only needs thin wiring, which is what D9's diff discipline
//! depends on. It also leaves the door open to upstreaming the crate later, per §6.1.
//!
//! Decisions implemented here are referenced by their spec identifiers (`D6`, `D13`, …);
//! see `docs/spec.md`.

// A test starts its helper programs directly; cash's own code starts every program through
// `spawn` (clippy.toml says why).
#![cfg_attr(test, allow(clippy::disallowed_methods))]

#[cfg(not(windows))]
compile_error!("cash builds only on Windows (spec D43)");

/// Accounts and their rights, for `sudo`, `su` and `cash doctor`.
pub mod account;
pub mod children;
// Claude Code's settings file, and whether Claude Code is on this machine.
pub mod claude_code;
// The user's shell verbs in Explorer's menus, for "Open cash here".
pub mod classes;
// The clipboard's text, for `pbcopy` and `pbpaste`.
pub mod clipboard;
pub mod cmd;
pub mod cmdline;
// Windows' code pages, converted through, for `iconv`.
pub mod codepage;
pub mod conin;
/// Waking a thread that waits for a line at the console, for `nc`.
pub mod conwake;
// A pseudo console and a screen to read it into, for the tests of programs on a terminal;
// not part of cash (W32-12).
#[cfg(any(test, feature = "pseudo-console"))]
pub mod conpty;
pub mod console;
pub mod ctrl_z;
pub mod devices;
// `sudo` elevating in this terminal by itself: the caller and the elevated cash.
pub mod elevate;
pub mod endless;
pub mod env;
// Windows' errors in `strerror`'s words, as the GNU tools print them.
pub mod errno;
// Writing to the Application event log, for `logger`.
pub mod eventlog;
pub mod exit;
// Session facts that rarely change, kept once worked out: the user, the machine's name,
// account names, what Terminal draws in.
pub mod facts;
// Byte-range locks on an open file, for `flock`.
pub mod filelock;
pub mod fold;
pub mod fs;
mod handle;
pub mod handles;
/// ICMP echo through the IP Helper API, for `ping`.
pub mod icmp;
mod imports;
/// Scoop's, the installer's or a portable `cash.exe`, told by its path.
pub mod install_layout;
pub mod job;
pub mod jobreg;
/// Directory junctions, for the installer's `current` directory.
pub mod junction;
pub mod locale;
// Physical memory, the commit charge and the page files, for `free`.
pub mod memory;
pub mod msys;
/// The machine's TCP/UDP sockets and their owning processes.
pub mod net;
pub mod path;
pub mod pipe;
pub mod poll;
// A process's priority class, and the niceness it stands for, for `nice` and `renice`.
pub mod priority;
pub mod process;
pub mod reparse;
pub mod resolve;
/// Which processes hold a file open, through the Restart Manager.
pub mod restart;
pub mod scoop;
pub mod session;
pub mod sessions;
pub mod shellopen;
/// Synchronous sockets, for the `/dev/tcp` and `/dev/udp` descriptors a child can use.
pub mod sockets;
pub mod spawn;
pub mod stdio;
/// Asking one process to stop, then making it: D21's `TERM`.
pub mod stop;
// Characters drawn by an installed font into a bitmap, for `figlet` (D84).
pub mod rasterize;
/// What the machine is, asked directly — the numbers `coolfetch` prints.
pub mod sysinfo;
pub mod terminal;
// A terminal's settings as `stty` sees them, over the console's four modes.
pub mod termios;
pub mod text;
// The setup's entry in Windows' list of installed apps, kept at the version installed.
pub mod uninstall_entry;
pub mod unix;
pub mod userpath;
#[cfg(any(test, feature = "pseudo-console"))]
pub mod vtscreen;
// The file systems `df` lists, asked so that one in trouble holds up no other.
pub mod volumes;
pub mod wide;
// Letting another account onto this desktop for `sudo -u USER` with a windowed program.
pub mod winstation;
// Times in the zone `TZ` names, formatted as Git Bash formats them.
pub mod zone;

pub use job::{JobConfig, JobObject};
