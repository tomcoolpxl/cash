---
title: Variables cash sets
summary: The `CASH_*` variables, the Bash variables cash sets, and how Windows' variables are seen.
see: export paths crlf keys config
---
## Names, and case

Windows variable names ignore case. cash reads them so when no variable is spelled
exactly: `$Path` and `$path` read `PATH`. The usual names (`PATH`, `HOME`, `TEMP`,
`USERNAME`, `SYSTEMROOT`, `APPDATA`, ...) are upper-cased as cash starts. A variable
inherited from Windows is the same one in any spelling with a capital in it:
`Path=x` and `export Temp=x` set `PATH` and `TEMP`. A name all in lower case is a
script's own, as in Bash, so `for path in "$@"` and `local temp` leave `PATH` and
`TEMP` alone. Your own variables keep their case: `$Foo` and `$FOO` are two, and with
only `FLAGS_help` set, `$FLAGS_HELP` is empty, as in Bash. Only a variable from Windows,
or one cash sets as it starts, is read in another case, and only by a name with a
capital in it: `$Seconds` reads `SECONDS`, and `$seconds` is unset until you set it.

## cash's own

- `CASH_VERSION`: cash's version. Test it to tell cash from Git Bash in a shared
  `.bashrc`: `if [ -n "$CASH_VERSION" ]; then ...`.
- `CASH_EOL`: exported as `lf`, the bundled `sed` and `awk` treat CR as data, as on
  Linux; unset, CRLF files stay CRLF (see `help crlf`).
- `CASH_TRANSIENT_PS1`: when set, a finished command's prompt is redrawn as this; it
  takes what `PS1` takes.
- `CASH_PS_ALT`: a prompt on the right side of the line.
- `CASH_MAX_SUBSHELLS`: how many background jobs and subshells may run at once, read at
  startup; default 256.
- `CASH_NO_RECORDS`: when set and not empty, an interactive cash keeps no records in
  `%LOCALAPPDATA%\cash`: not the directory each command ran in (Ctrl-R's list of this
  directory's commands), nor the directories you go to.
- `CASH_DEBUG_SESSION`: when set, cash says at startup whether its session job object
  and UTF-8 console are in place.
- `CASH_AGENT_GUARD`: when set, decides `shopt agentguard` for a `-c` command: `0`,
  `off` or empty turns it off, anything else on. Unset, the option is on only for a
  command run as `agent\bash.exe` for an AI agent (`help agents`).
- `PID`: cash's process id, read-only; the same as `BASHPID`.

## Bash's, as cash sets them

- `PATH`: reads Unix-style, `/c/Windows:/c/tools`; programs get the Windows form (see
  `help paths`).
- `HOME`: from `USERPROFILE` when not set, spelled `C:/Users/me`.
- `TMPDIR`: from `TEMP` when not set. `/tmp` is that directory.
- `TERM`: `xterm-256color` when not set, as Git Bash sets it, and exported. Windows
  Terminal and the console set none, and without one `dircolors` and other programs
  that read it find no terminal to colour. A `TERM` you set, even empty, is kept.
- `SHELL` and `BASH`: cash's own path. `BASH_VERSION` is `5.3.15(1)-release`, the Bash
  cash follows.
- `OSTYPE` is `windows`; `MACHTYPE` is like `x86_64-pc-windows`; `HOSTNAME` is the
  machine's name.
- `HISTFILE`: `~/.cash_history` in an interactive shell unless set, so cash's history
  does not mix with Git Bash's; a script has none, as in Bash.
- `PS1`: `\s-\v\$ ` in an interactive shell unless set; `PS2` `> `; `PS4` `+ `.
- `SHLVL`, `PWD`, `OLDPWD`, `PPID`, `UID`, `EUID`, `RANDOM`, `SECONDS`, `EPOCHSECONDS`,
  `PIPESTATUS`, `FUNCNAME`, `BASH_SOURCE`, `LINENO` and the rest work as in Bash.
- `COLUMNS` and `LINES` follow the terminal before each prompt.

## Bash's, as cash reads them

`PS0`, `PS1`, `PS2`, `PS3`, `PS4`, `PROMPT_COMMAND` (a string or an array), `CDPATH`
(for `cd`; entries may be spelled `C:/x` or `/c/x`, separated by `:` or `;`),
`HISTSIZE`, `HISTFILESIZE`, `HISTCONTROL`, `HISTIGNORE`, `HISTTIMEFORMAT`, `TIMEFORMAT`,
`TMOUT`, `FUNCNEST`, `GLOBSORT`, `BASH_ENV` (for scripts), `ENV` (for `sh`), `FCEDIT`
and `EDITOR` (for `fc`), `VISUAL` and `EDITOR` (for `Ctrl-X Ctrl-E`), `TZ` (exported),
`LS_COLORS` (for `ls`), `NO_COLOR` (no colour in errors and `top`), `IFS`, `OPTIND`,
`OPTARG`, `REPLY`, `INPUTRC` (the key bindings file, `~/.inputrc` if unset).

Not read: `MSYSTEM`, `MAIL`, `FIGNORE`, `EXECIGNORE`,
`PROMPT_DIRTRIM`, `BASH_COMPAT`.

## Windows', as cash reads them

- `PATHEXT`: the extensions a command name may leave out (`.exe`, `.cmd`, ...).
- `COMSPEC`: what runs `.bat` and `.cmd` files; `cmd.exe` if unset.
- `USERPROFILE`, `HOMEDRIVE` and `HOMEPATH`: where `HOME` comes from.
- `TEMP` and `TMP`: `TMPDIR` and `/tmp`.
- `SYSTEMROOT`: where cash finds Windows' own programs.
- `USERNAME`, `USERDOMAIN`, `COMPUTERNAME`: `whoami`, `logname`, `hostid`.
- `WT_SESSION`, `TERM_PROGRAM`: which terminal cash runs in.
