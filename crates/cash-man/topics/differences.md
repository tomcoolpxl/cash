---
title: Differences from Bash
summary: Every place cash knowingly behaves unlike Bash 5.3 or Git Bash, each with its reason.
see: paths crlf job-control elevation vars config
---
## Why there are differences at all

cash runs unmodified Bash scripts, but it runs them on Windows, as a native
program, not on an emulated Unix as Git Bash does. Where Windows has no equivalent, or
where Bash's behaviour would break Windows files or programs, cash differs, on purpose
and in the fewest places it can.

## Paths and names

- `pwd` prints `C:/src`, not `/c/src`: printed paths become arguments to Windows
  programs. `$PATH` alone reads `/c/...`, because its entries are separated
  by colons; an entry a script adds from `$PWD` or `$HOME` keeps `C:/`, which a
  split on `:` cuts in two (`help paths`). The same colon ends a `sed` address
  delimited by `:` that holds `$PWD`, and a loop that climbs the tree with
  `dir=${dir%/*}` until `dir` is empty never ends, as `C:` has no `/` left to cut:
  test for `*/*` instead; rbenv, pyenv and nvm climb so, and a marker file they look
  for (`.python-version`, `package.json`) in a directory above ends the climb. Nor does
  one that climbs with `dirname` until it reaches `/`, as asdf 0.15 does: `dirname C:`
  is `C:`, in Git Bash too; nor one that climbs with `cd ..` until `$PWD` is `/`, as
  direnv's `find_up` does: `C:/..` is `C:/`. And bats' `load` takes a path for absolute
  only when it starts with `/`, so a test file's `load` fails. `shopt -s unixpaths`
  spells paths `/c/...` as Git Bash does, and a drive's root `/` after a climb past it,
  and all of these run unchanged (`help paths`).
- Globbing and `find -name` ignore case, as the file system does; `shopt -u nocaseglob`
  turns that off.
- Reading a variable from Windows, or one cash sets as it starts, ignores case when no
  name is spelled exactly and the name has a capital in it: `$Path` reads `$PATH`. A
  script's own variables keep their case, as in Bash, and an all-lower-case name
  (`$shell`, `$path`) is a script's own, unset until the script sets it. A variable
  inherited from Windows is set in any spelling with a capital, `Path=x`.
- At the prompt, an unquoted `C:\...` or `\\server\share` keeps its backslashes, and so
  does a relative `dist\windows` that names a path where Bash's `distwindows` names
  nothing (`shopt winpaths`; off in scripts).
- `sh`, `bash` and `cash` always run cash, however they are started: otherwise `bash`
  is WSL's launcher and the script goes on under Linux. Started as `sh`,
  cash runs in POSIX mode, as Bash does. Programs started from cash (`node`, `make`) find
  cash for `sh` and `bash` too: the directory with cash by those names (`help agents`) is
  first on PATH inside cash. From PowerShell, `bash` is still WSL's, and so it is for
  Python's `subprocess`, which looks in System32 before PATH (`help agents`).
- `$SHELL` names cash: `make`, `npm` and editors read it to choose a shell.
- `which ls` prints `C:/.../cash.exe/ls`, a path to no file that cash runs as `ls`: a
  builtin has no file, and scripts run what `which` prints.
- `uname -s` is `Windows_NT` and `$OSTYPE` is `windows`, not `MINGW*` or `msys`: cash is
  not MSYS.
- In a directory whose path is over 258 characters, programs start in its 8.3 short name.

## Line endings

- `\r\n` ends a line in `$(...)`, `read`, `mapfile` and here-documents: Python, .NET and
  `cmd` write CRLF.
- The bundled `sed` and `awk` keep CRLF files CRLF and match their lines without the CR,
  so `sed 's/.$//'` removes the last visible character, not the CR; naming `\r` or
  `CASH_EOL=lf` gives Linux's behaviour. `rev` keeps a CRLF line's CR at
  its end.

## Files and permissions

- `test -x` needs an execute permission and an executable kind of file (an extension in
  `PATHEXT`, or a `#!` line): Windows grants execute on every file.
- `chmod` changes only the read-only attribute; `chmod -x` and the other bits Windows
  cannot store warn or say nothing, and return 0. A directory's read-only attribute bars
  no write into it on Windows (Explorer sets it to mark a customised directory), so
  `chmod -w` sets it on no directory, `-w` finds a directory writable whatever the
  attribute, and `rm` and `rmdir` take a directory that carries it, which Windows alone
  refuses to remove.
- `id`, `$UID` and `$EUID` give the account's RID, and 0 in an elevated shell, so
  `[ "$EUID" -eq 0 ]` means "running as Administrator".
- Descriptors above 2 reach builtins and cash's own tools, not Windows programs. `/dev/stdout` and `/dev/fd/N` share the descriptor rather than reopen the
  file.
- `[ -s file ]` is false for App Execution Aliases, which are empty files.
- A script that deletes the shell's current directory from inside it (`rm -rf` of its
  own temporary directory, as a test's teardown does) goes on, and a program it then
  starts runs in the nearest directory above that still exists: Windows starts no
  program in a deleted directory, where Linux lets a child inherit it.

## Processes, jobs and signals

- Elevated and `detach`ed programs, and GUI programs on an orderly exit, outlive cash;
  everything else it started does not. `disown` forgets a job
  but cannot take it out of cash's job object.
- `sudo`, `su` and `sudoedit` are cash's own, elevating, or running as another account,
  in this terminal by themselves: there
  is no root account, `root` means this account elevated, and an elevated or other
  user's shell is always a new cash, as Windows raises no running process (see
  `help elevation`).
- `kill -STOP` and Ctrl-Z suspend a program's threads; Windows has no `SIGSTOP`.
- `kill -TERM` ends a console program at once, gives a background job a Ctrl-Break and
  a second, and gives a program with a window five seconds after asking it to close. A
  cash script that another process sends `TERM`
  ends at once too, its `TERM` and `EXIT` traps not run; Ctrl-C and `kill -TERM $$` do
  run them. `kill 0` reaches the jobs cash started, and `kill -1` is refused.
- `$!` of a background job that starts no program is a number of cash's own (4n + 1),
  since the job runs on a thread, not a forked process.
- A `CHLD` trap runs once per child process cash reaps; builtins and bundled tools run
  none.
- `kill -l` and `trap -l` list Linux's 31 signals by Linux's numbers, not Git Bash's
  (`USR1` is 10, not 30). Windows cannot send a program `USR1`, `PIPE`, `ALRM` and the
  rest, so `kill` refuses to; a trap on one runs only when the shell sends it to itself.
- A program on `PATH` whose reader went away ends as it chooses, not with 141; cash's
  own tools end with 141.
- `time` and `times` count a child that is still running.
- `pgrep`, `pkill`, `pidof` and `killall` match names without case and with `.exe`
  optional, and never signal the shell or system processes.
- `>(...)` hands a builtin a named pipe and a program a temp file read as it is
  written.
- `<(...)` is a named pipe, `//./pipe/cash-procsub-PID-N`, not `/dev/fd/63`; `-p`, `-e`
  and `-r` are true of it while it is open, and a program of Git for Windows' gets it
  as `\\.\pipe\...`. Its directory cannot be entered: `cd "$(dirname "$f")"` fails, as
  Windows will not make the pipe namespace a working directory.

## Tools

- `bc` is POSIX bc: GNU bc's extensions are errors that say so, and a failed
  calculation exits 1.
- `ping` is Linux's, not `ping.exe`; `find`, `sort`, `timeout`, `more`
  and others also hide Windows programs of the same name (`help` marks them).
- `fuser`, `lsof` and `ss` show what Windows' tables hold: no queue sizes or working
  directories, and `lsof`'s FD is 0 to 2 for the standard handles and a handle value, not a
  descriptor, for the rest. Unelevated, `lsof` lists the files of your own processes; `sudo lsof` lists all.
- `ls` colours when it writes to a terminal, with no alias needed. `stat` is
  cash's own, and `which` knows about builtins.
- `7z` says directory where 7-Zip says folder: `Directories: 2`, `Directory = +`
  with `-slt`; a script that reads 7-Zip's words looks for both.
- `clear` and `reset` ignore terminfo; `getopt -s csh` is refused.
- `awk`'s `system()` and pipes, and sed's `e`, run cash, not `/bin/sh`.
- A bundled tool is a process of its own: a crash cannot take the shell with it, at
  the cost of a process start per call.

## The shell itself

- Arithmetic, `unset`, `read`, `printf -v` and `declare` never run a `$(...)` hidden in an
  array subscript inside a value: Bash does, a well-known injection hole.
- Functions nest at most 500 deep when `FUNCNEST` is unset; Bash crashes somewhere past
  600.
- History is not cut while `HISTSIZE` and `HISTFILESIZE` are unset, and lives in
  `~/.cash_history`.
- `\v` and `\V` in a prompt give cash's version; `$BASH_VERSION` is Bash's.
- Tab completes a typed `*` or `?` as a glob: no Windows file name can hold them.
- At the prompt, a program of Windows' own (`net`, `xcopy`, `taskkill`, `cmd`: anything
  in System32) gets `*` and `?` as typed, as it does from cmd, which never globs; a
  program anywhere else gets the shell's globbing (`shopt winglob`; off in scripts).
- `Ctrl-R` opens a list of the history to pick from, not Readline's search as you type;
  `bind '"\C-r": reverse-search-history'` puts the search back (see `help keys`).
- `exec -a NAME` and `exec -l` are refused for programs other than cash: Windows cannot
  give a program an `argv[0]` of its own.
- In a Windows Console window (no Windows Terminal), Windows PowerShell 5.1 switches the
  font to the raster one, 8 by 12 pixels, when the console's code page is UTF-8, as
  cash's is; the whole window is redrawn in it. cash puts its starting font back at the
  next prompt. PowerShell 7 and the other code pages leave the font alone.

## Not there

- vi editing mode is reedline's: Readline's vi keymaps, without its `vi-insert`/
  `vi-command` names for `bind -m`.
