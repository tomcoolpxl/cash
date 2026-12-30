---
title: Configuration
summary: The config file's keys and defaults, cash's command-line options, and the startup files it reads.
see: cashctl shopt set keys vars
---
## The config file

`%APPDATA%\cash\config.toml`. A missing file means the defaults; a file that does not
parse is reported and the defaults are used. Unknown keys are ignored. `cash --config
FILE` reads another file (and fails if it is missing); `cash --no-config` reads none. An
option on the command line wins over the file, the file over the default.

    [ui]
    syntax-highlighting = true            # colour the line as you type

    [experimental]
    # OSC 133 command marks, OSC 9;9 directory
    terminal-shell-integration = true
    zsh-hooks = false  # zsh-style preexec and precmd functions

- `syntax-highlighting`: default `true`; `--enable-highlighting=false` turns it off for
  one run.
- `terminal-shell-integration`: default `true`. Windows Terminal and VS Code use the marks
  to jump between commands and to open new tabs in the same directory.
  `--enable-terminal-integration=false` turns it off for one run.
- `zsh-hooks`: default `false`; `--enable-zsh-hooks` turns it on.

## Startup files

- An interactive shell reads `%ProgramData%\cash\cashrc` for every user, then
  `~/.bashrc`, then `~/.cashrc`, so cash-only lines can go in the last without breaking
  Git Bash. `--norc` reads none of them; `--rcfile FILE` reads FILE instead.
- Before them, an interactive shell takes the key bindings of `$INPUTRC`, or else
  `~/.inputrc`, as Git Bash's readline does; `help bind` says what of it cash follows.
  It also does what Git Bash's `/etc/profile` does: puts `~/bin` first on PATH when it is
  a directory, sources each `~/bash_completion.d/*.bash`, and turns on `shopt -s
  no_empty_cmd_completion`. The startup files may undo any of it; `--norc` skips it.
- After them, when none set a prompt (`PS1` still Bash's `\s-\v\$ `, no
  `PROMPT_COMMAND`), it takes the starter's: the directory and Git branch, then `❯`.
- A login shell (`cash -l`) reads `%ProgramData%\cash\profile`, then the first of
  `~/.bash_profile`, `~/.bash_login` and `~/.profile`; `--noprofile` skips them.
- A script reads `$BASH_ENV` if it is set, as Bash does.
- `cash --init-rc` writes a starter `~/.bashrc` when you have neither file.

## Command-line options

Bash's: `-c COMMAND`, `-s`, `-i`, `-l`/`--login`, `-e`, `-u`, `-x`, `-v`, `-n`, `-f`,
`-C`, `-o OPTION`, `+o OPTION`, `-O SHOPT`, `+O SHOPT`, `--posix`, `--norc`,
`--noprofile`, `--rcfile FILE`, `--noediting`. `cash --help` lists them all.

cash's own:

- `cash doctor`: check the tools on `PATH` and what cash will run.
- `cash help [NAME]`: this help, from PowerShell or cmd.
- `cash --add-to-path`: put the directory of this `cash.exe` on your user PATH, so `cash`
  works from any window; `--remove-from-path` takes it off. `cash doctor` says whether it
  is there.
- `cash --terminal-profile`: add a cash profile to Windows Terminal;
  `--remove-terminal-profile` takes it away.
- `cash --explorer-menu`: "Open cash here" on directories in Explorer;
  `--remove-explorer-menu` takes it away.
- `cash --associate-sh`: `.sh` scripts open with cash, or cash is in their "Open with"
  where another program has them; `--remove-sh-association` takes it away.
- `cash --cd DIR`: start in DIR, before the startup files, as Git Bash's `--cd`.
- `cash --link-tools [--add-to-path] [DIR]`: hard links (`ls.exe`, `sed.exe`, ...) that
  programs outside cash can run; `--unlink-tools` removes them.
- `cash --agent-bash`: `agent\bash.exe` and `agent\sh.exe` beside `cash.exe`, hard links to
  it: for Claude Code, which takes a Bash only by that name (see `help agents`), and for
  the programs cash starts, which find them first on PATH. Both installers make them.
- `cash --claude-code`: those links, then `CLAUDE_CODE_GIT_BASH_PATH` set to that
  `bash.exe` in the `env` block of Claude Code's `~/.claude/settings.json`;
  `--remove-claude-code` takes the setting out when it names a cash link.
- `--disable-color`, `--disable-bracketed-paste`, `--noenv`, `--xtrace-file FILE`.

`cash doctor` and `cash help` give way to a script of that name in the current directory.

## Changing the running shell

- `shopt` and `set -o`: Bash's options, plus cash's `winpaths` (see `help paths`) and
  `winglob` (see `help differences`). Globbing ignores case unless `shopt -u nocaseglob`.
- `cashctl gui-apps close`: GUI programs close when cash exits, for this session;
  `cashctl gui-apps outlive` is the default (see `help job-control`).
