//! The tests that drive `cash.exe`, built as one test executable.
//!
//! Cargo makes every file directly under `tests/` an executable of its own, and each
//! linked the whole shell and carried its own debug info: 55 of them made a test build
//! slow to link and gigabytes large. As modules of this one executable they link once
//! (the Cargo book's advice, and matklad's "Delete Cargo Integration Tests").
//!
//! nextest, which CI and `cargo xtask` use, still runs every test in a process of its
//! own; plain `cargo test` runs them on threads of one process, as it always ran the
//! tests of one file. They are in nextest's slow lane (`.config/nextest.toml`), which its
//! default profile leaves out. To run one file's tests:
//!
//! ```text
//! cargo nextest run --profile slow -p cash -E 'binary(it) and test(/^acceptance::/)'
//! cargo test -p cash --test it acceptance::
//! ```
//!
//! Beside this executable: `integration_tests.rs`, which has a harness of its own, and
//! the ConPTY suites `conpty_interactive_tests.rs`, `pty_oracle.rs` and `pty_latency.rs`.

// A test starts the programs it checks directly; the rule that cash's own code starts
// every program through `cash_win32::spawn` (clippy.toml) is not for it.
#![allow(clippy::disallowed_methods)]

mod abbr;
// Abbreviations kept across sessions in `%APPDATA%\cash\abbreviations`.
mod abbr_store;
// cash's own acceptance corpus — §4's divergences and every decision wired into the
// shell, asserted against the real cash.exe.
mod acceptance;
// The awkward corners: spaces in paths, empty files, nesting, and the boundaries where
// two decisions meet.
mod acceptance_edge_cases;
// `cash --agent-bash`: `agent\bash.exe` beside cash.exe, the name Claude Code takes.
mod agent_bash;
// `agentguard`: the agent's shell refuses a here-document, a PowerShell here-string and a
// command cut off inside a quote; plain cash, a script file and a sourced function keep theirs.
mod agent_guard;
// Indexed arrays as Bash has them: negative indices, `[expr]=` in a list, namerefs.
mod arrays;
// D11/D22: `$!` and background job identity.
mod background_pid;
// EXE-03, EXE-06, EXE-08: background jobs of builtins start, run beside the foreground, and end.
mod background_builtins;
mod bash_gaps;
mod batch_relative_path;
mod bc;
mod bc_cash;
// ARCH-02, ARCH-09, ARCH-10: what a user sees names cash, not brush.
mod brush_names;
// A builtin's output gathered into larger writes, in its place among everything else.
mod builtin_output;
// Comprehensive parameter matrix across builtins.
mod builtin_parameters;
mod bundled_paths;
// `bzip2`, `bunzip2` and `bzcat`: bzip2 1.0.8's golden output, and the file handling.
mod bzip2_builtin;
// PowerShell's `& script.ps1` typed at the prompt.
mod call_operator;
mod cd_errors;
// `chown` and `chgrp`: nothing changed, said once, status 0; GNU's errors kept.
mod chown_builtin;
// `cash --claude-code` and `--remove-claude-code`: cash's agent link in Claude Code's settings.
mod claude_code;
// `pbcopy`, `pbpaste`, `uuidgen` and `xdg-open`: the clipboard round trip, util-linux's
// golden output, and `start` under the name scripts try first.
mod clipboard_and_small_tools;
// `command_not_found_handle`, run as Bash runs it: the command and its arguments, in a
// subshell, its status the command's; the install hint only without one.
mod command_not_found_handle;
// The binary, a run of it isolated from the user's settings, and a scratch directory.
mod common;
// D40: `docker completion bash` and friends, which need bash-completion's helpers.
mod completion_scripts;
// D40: completion is the one part of the shell with no command-line surface, so these
// drive a `Shell` directly.
mod completion_windows;
// D68: the font of a Windows Console window after a program switched it to a raster one.
mod console_font;
mod console_read;
mod console_window;
// `column`, util-linux's, against its golden output and on its own.
mod column_builtin;
// coolfetch system banner.
mod coolfetch;
// Fixes ported from uutils coreutils into cash's `cp` and `sort`, against GNU's.
mod coreutils_ports;
// sextant, the shooter drawn with text.
mod sextant;
// figlet (D84): fonts found, control files, standard input, the width, -I.
mod figlet;
// EXE-04: `coproc` ends when its input does, and is a job with a pid.
mod coprocesses;
// Inputs that used to take the whole shell down: deep recursion, and panics.
mod crash_safety;
// M2: real scripts, written the way they are written on Linux.
mod corpus;
// BIN-05: every `tests/corpus` case against the oracle's frozen output.
mod corpus_goldens;
// The times `cp` gives a copy, as GNU's `cp` gives them.
mod cp_times;
mod crlf_scripts;
// D13: what the keyboard's Ctrl-C does to a script, outside `read`.
mod ctrl_c;
// cash's prompt when the startup files set none.
mod default_prompt;
// D7: `/dev/stdin`, `/dev/stdout`, `/dev/stderr` and `/dev/fd/N` as the shell's descriptors.
mod dev_descriptors;
// `/dev/tcp/HOST/PORT` and `/dev/udp/HOST/PORT` in redirections: a socket in the
// descriptor table, both ways, and Bash's two lines when it cannot be opened.
mod dev_sockets;
// `df` with a drive that does not answer, and the place of `cut`'s and `od`'s errors.
mod df_cut_od;
// `diff` and `cmp`, uutils diffutils' behind GNU's interface, against GNU diffutils' output.
mod diff_builtin;
mod directory_stack;
mod disown;
mod doctor_busybox;
// `cash doctor` on Scoop and git, named first.
mod doctor_tools;
// D22: a job's pid names the process cash started, or none, after the job has ended.
mod ended_children;
// D3/D5: what a script sees of its environment, and the here-document deadlock.
mod environment_contract;
// Errors that abandon the whole top-level command.
mod error_jumps;
// 13.4: errors as Bash words them, named by file and line, coloured only on a terminal.
mod error_messages;
// Expansions as Bash performs them.
mod expansions;
// Extended patterns, `!(…)` above all.
mod extensionless_lookup;
mod extglob;
// D75: F1 at the prompt, the one-screen help on the alternate screen, and `cash-help`.
mod f1_help;
// find and xargs parity.
mod find_xargs;
mod finished_command_orphans;
// `flock`, util-linux's, against its golden output; the lock across processes and
// descriptors.
mod directory_history;
mod flock_builtin;
// `free`, `nice` and `renice`: procps' layout on Windows' counters, and the priority classes.
mod free_nice;
mod fuser_lsof;
// `getconf` and `locale`: glibc's interfaces with the values Windows has.
mod getconf_locale;
// Git for Windows' profile and inputrc defaults: ~/bin, completion scripts, PageUp/Down.
mod git_bash_defaults;
// Git's git-completion.bash, loaded on the first completion after `git`.
mod git_completion;
// Git for Windows' git-prompt.sh (`__git_ps1`), sourced from the Git install.
mod git_prompt;
// BIN-05: Git's prompt scripts against Git Bash's frozen output.
mod git_prompt_goldens;
// `grep`, `egrep` and `fgrep`: GNU grep 3.12's golden output, and the CRLF rule.
mod grep_builtin;
mod gui_apps_outlive;
// `gzip`, `gunzip` and `zcat`: GNU gzip 1.14's golden output, and the file handling.
mod gzip_builtin;
// `head`: where it leaves a file under its standard input.
mod head_builtin;
mod held_descriptors;
// `exec`, and the redirections of compound commands and function calls, as Bash 5.3.
mod exec_redirections;
// `help` and `cash help`: the catalogue covers every builtin, and its pages, topics and
// search.
mod help_catalogue;
// Here-documents as Bash reads and writes them.
mod here_documents;
// `hexdump`, util-linux's, against its golden output: the format language in full.
mod hexdump_builtin;
// `iconv`: glibc's options on Windows' code pages, against glibc's own output.
mod iconv_builtin;
// D22/§4 #20: $UID agreeing with `id`, and `jobs -l`.
mod identity_and_jobs;
// D69: `cash --init-rc`, the starter ~/.bashrc Scoop writes for a user with none.
mod init_rc;
// Readline's init file, `~/.inputrc`, at startup and through `bind -f`.
mod inputrc;
// The `install it: winget install …, or scoop install …` line after `command not found`,
// at an interactive prompt only, from the table of `help tools`.
mod install_hint;
// The installer's own steps: `cash --install-finish`, `--install-remove` and `--update`,
// against a fake install directory with the test's cash.exe copied in as a version.
mod installer;
// Text that must never become a command: `start`'s target, a twice-expanded subscript.
mod injection;
mod job_groups;
mod kill_family;
// A job a signal ended is told of by the signal, in `jobs` and in a script's notice.
mod killed_jobs;
// D21/D22: what a kill target means, including the `kill 0` that used to signal the
// whole console.
mod kill_targets;
mod kill_term;
mod line_ending_tools;
mod link_tools;
// `ln -s`: a junction for a directory without the privilege for symbolic links.
mod ln_links;
// `logger`: to the Application event log, read back with wevtutil; util-linux's -s line.
mod logger_builtin;
// Programs started from a directory too long for Windows to start one in.
mod long_directories;
// A `TEMP` in 8.3 form taken to its long form as cash starts.
mod long_temp;
mod ls_builtin;
mod man_examples;
mod man_pages;
mod msys_args;
mod namerefs;
// `cash --add-to-path`, `--remove-from-path` and doctor's `path` line: the directory that
// stands for this cash.exe on the user PATH, per layout.
mod own_path;
// `nc`, OpenBSD netcat's: connecting, scanning, listening and the data between the two.
mod nc_builtin;
// D48: one pager behind `less` and `more`.
mod pager;
// D3: every spelling of a directory in every place a script writes a path.
mod path_spellings;
mod ping;
// The offer a portable cash makes once at its first prompt: PATH, the Terminal profile,
// the tool links.
mod portable_offer;
// D11/D26: pipelines that actually overlap, and `read -t`.
mod pipeline_concurrency;
// EXE-02: an error, `exit` or `break` in a pipeline stage ends only the stage.
mod pipeline_errors;
// How a test asks whether a process is gone, when its pid may be another's by now.
mod process_identity;
// A `<(…)` inside a word, as in `--file=<(cmd)`, is part of the word.
mod process_substitution_words;
// D48: `ps`, which uutils does not carry.
mod ps_builtin;
// `sudo` elevating in this terminal by itself; asks UAC, so run by hand.
mod pure_bash_corpus;
mod sudo_in_terminal;
// `pwd -W`, MSYS2 Bash's, and `pwd -P` in cash's spelling.
mod pwd_forms;
// `read -t`, `-d`, `-n` and `-s` at a console, which collects a line unless told not to.
mod read_console;
// How `read` splits a line at IFS and escapes, and `mapfile -d ''`, as Bash 5.3.
mod read_splitting;
mod real_world_tests;
// `suspend`, `mkfifo` and `stdbuf`: builtins that refuse in Bash's and coreutils' words.
mod refusals;
// D3/D7/D8/D34/D35: what cash says it will run vs what it runs.
mod resolution_honesty;
// `rm -r` takes a junction inside a directory away as the link it is, its target or not.
mod rm_links;
// `rm` removes the directory it runs in, the shell's, as a trap at exit asks.
mod rm_own_directory;
// EXE-07: a script that does not parse runs a complete command at a time, up to the error.
mod run_by_command;
// `select`, a bash construct cash could not parse at all.
mod select_clause;
mod shebang_dispatch;
// D10: the working directory, environment and PATH are the shell's, not the process's.
// EXE-12: the name a cash is started by, as bash, sh or exec -a.
mod shell_names;
mod shell_state;
// Assignments to the variables the shell keeps itself.
mod small_tools;
mod special_variables;
mod ss;
mod stat_builtin;
// `stty`: GNU's words on the console's modes, and `stty -echo` hiding what `read` reads.
mod stty_builtin;
// $BASH_SUBSHELL and the `set -x` prefix count what Bash counts.
mod subshell_levels;
// `sudo`, `su` and `sudoedit`, as far as they go without a UAC prompt or a password.
mod sudo;
// `rar` and `unrar`: WinRAR 7.23's golden output.
mod rar_builtin;
mod sevenzip_builtin;
// `tail`: the end of a pipe, of a file of whole blocks, and of a followed file.
mod tail_builtin;
// `tar`: GNU tar 1.35's golden output, Windows' own tar.exe, names and links.
mod tar_builtin;
mod terminal_profile;
// D48/D49/D56: the bundled awk, sed and bc in a pipeline.
mod text_tools;
// top builtin batch mode and monitoring.
mod top_builtin;
// `touch`, cash's own: an operand it cannot touch, and its times.
mod touch_builtin;
// `tput` against ncurses 6.6's frozen output for xterm-256color, and the console's size.
mod tput_builtin;
mod tree_builtin;
// `watch`: procps's options and exits, and the live screen on a pseudo console.
mod watch_builtin;
mod where_command;
mod winglob;
mod winpaths;
// `xxd`, vim's, against its golden output: the dump, `-i`, `-p`, `-a`, colour and `-r`.
mod xxd_builtin;
// `xz` and its five other names: XZ Utils 5.8's golden output, and the file handling.
mod xz_builtin;
// rm, sort, tee, uniq and shuf, taken from uutils: their messages are English, not ids.
mod uutils_messages;
// D82: `shopt -s unixpaths`: paths shown `/c/...`, a Windows program handed `C:/...`.
mod unix_paths_mode;
// D80: `z`, the directory jump, on a record of directories made for the test; its Tab completion.
mod z_jump;
// `zip`, `unzip` and `zipinfo`: Info-ZIP's golden output, Windows' own readers and writers.
mod zip_builtin;
// `zstd`, `unzstd` and `zstdcat`: zstd 1.5.7's golden output, and the file handling.
mod zstd_builtin;

// The upstream bc suite (see bc.rs) reaches its test library as `crate::plib`.
use bc::plib;
