---
title: Installing and updating
summary: What the installer and the Scoop install set up, the optional steps, and how to upgrade while a cash window is open.
see: config keys ls which
---
## The installer

`cash-vX.Y.Z-setup.exe`, on the releases page (https://github.com/tomcoolpxl/cash/releases),
installs cash for your account alone: no administrator, no UAC prompt. It puts the files
in `%LOCALAPPDATA%\Programs\cash\X.Y.Z\`, points the `current` directory beside them at that
version, puts `current` on your PATH so `cash` is a command everywhere, adds the Windows
Terminal profile and a Start-menu entry, makes `bash.exe` and `sh.exe` in `current\agent`
for Claude Code and for the programs cash starts (`help agents`), and writes the starter
`~/.bashrc` the first time. The Start-menu entry opens Windows Terminal with the cash
profile (cash in a console window on a Windows without Terminal). The options:

- **Make the tools programs on PATH**, on by default: `ls.exe`, `sed.exe`, `awk.exe` and
  the rest in `%LOCALAPPDATA%\Programs\cash\bin`, first on your user PATH, so editors,
  `make`, `npm`, PowerShell and scripts outside cash get cash's tools ahead of Git's.
- **Add "Open cash here" to Explorer**, on by default: right-click a directory, or the
  empty space inside one, to open cash there. On Windows 11 it is under "Show more
  options". `cash --explorer-menu` and `cash --remove-explorer-menu` do the same at any
  time.
- **Open .sh scripts with cash**, on by default: a double-click, or `start x.sh`, runs
  the script in cash. Where Git for Windows has `.sh` already, it keeps the double-click
  and cash joins the "Open with" menu; a choice made there, or in Settings > Apps >
  Default apps, wins. `cash --associate-sh` and `cash --remove-sh-association` do the
  same at any time.
- **Use cash as Claude Code's Bash**, on by default when Claude Code is on the machine:
  sets `CLAUDE_CODE_GIT_BASH_PATH` in the `env` block of `~/.claude/settings.json` to
  `current\agent\bash.exe` (`help agents`). Unticked, it leaves the file as it is.
  `cash --claude-code` and `cash --remove-claude-code` do the same at any time.
- **Also install Scoop**, off by default: runs Scoop's own installer last, for the rest of
  your command-line tools (`scoop install jq`).

`winget install tomcoolpxl.cash` downloads this setup and runs it silently, with the
tool links, the Explorer entry, the `.sh` association, and cash as Claude Code's Bash when
Claude Code is on the machine. Either way, the setup will not install beside a cash
that Scoop installed. For scripts, the setup runs silently:

    ./cash-v1.5.0-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART \
        /TASKS=links,explorer,sh,claude,scoop

`/DIR=` names another directory; `/TASKS=` lists the options to turn on (`links`,
`explorer`, `sh`, `claude`, `scoop`), none when empty; in a silent install `claude` acts
only when Claude Code is on the machine. Uninstall from Settings > Apps >
Installed apps: the tool links, the Terminal profile, the Start-menu and Explorer
entries, the `.sh` association, Claude Code's setting when it names cash, the PATH
entries and the files go; your `~/.bashrc`, history and config stay.

The setup is not signed. Downloaded with a browser, Windows shows SmartScreen's
"unknown publisher" prompt once; "More info", then "Run anyway". A download by winget or
Scoop gets no such prompt.

### Upgrading an installed cash

    cash --update --check  # says whether a newer release is out
    cash --update          # fetches it, checks its SHA-256 and installs it

The new version goes into a directory of its own and `current` moves to it: the windows
you have open keep running the version they started with, new windows get the new one.
Windows' list of apps (Settings > Apps, `winget list`) shows the new version too.
Version directories no window runs any more are removed. A cash installed by Scoop says
`scoop update cash` instead; a cash unpacked from the zip by hand says where to download
the new one.

## Portable: the zip

The release zip holds `cash.exe` and the licence notices, nothing else is needed: the C
runtime is linked in, every tool and this help are inside the one file. Unpack it
anywhere and run it. At its first interactive prompt a portable cash asks, once, whether
to put itself on your PATH (so `cash` is a command in any window), whether to add the
Windows Terminal profile and whether to put its tools on PATH for other programs; Enter
means no, and the answers are kept in `%LOCALAPPDATA%\cash\portable-offer`
(delete that file to be asked again; `CASH_NO_OFFER=1` never asks). Nothing changes
without a yes, and the same things stay commands at any time: `cash --add-to-path`,
`cash --terminal-profile` and `cash --link-tools --add-to-path`, with
`--remove-from-path`, `--remove-terminal-profile` and `--unlink-tools` to undo them.
`cash doctor` says whether new windows will find cash. `cash --update --check` says when a newer zip is on the
releases page; a portable cash does not replace itself.

## What the Scoop install does

`scoop install cash` puts `cash.exe` in place, adds a cash entry to the Start menu's
"Scoop Apps" (Windows Terminal with the cash profile), and runs these, each quietly:

- `cash --terminal-profile`: a "cash" profile in Windows Terminal, with the logo and
  command marks on. Restart Terminal if it does not show. `cash --remove-terminal-profile`
  takes it out; the uninstall does that too.
- `cash --agent-bash`: `current\agent\bash.exe`, cash by the name Claude Code takes for
  its Bash (`help agents`), and `sh.exe` beside it. The directory is not on Windows' PATH;
  cash puts it first on its own when it is not there yet, so the programs it starts get
  cash for `sh` and `bash`.
- `cash --claude-code --if-installed`: only when Claude Code is on the machine (a
  `~/.claude` directory, `claude` on PATH, or `~/.local/bin/claude.exe`), Claude Code's
  `settings.json` names that link as its Bash. `cash --remove-claude-code` takes it out;
  `scoop uninstall cash` does too.
- `cash --link-tools`: when you have asked for the tool links before (below), they are
  refreshed to point at the new `cash.exe`.
- `cash --init-rc --once`: the first time only, and only when you have neither `~/.bashrc`
  nor `~/.cashrc`, a starter `~/.bashrc` with a prompt, aliases and history settings.
  `cash --init-rc` writes it again by hand.

`cash doctor` checks the result: that programs started from cash get cash for `sh` and
`bash`, which Windows programs a builtin hides, whether the tool links are current, and
what is worth adding.

## Optional, once

- **"Open cash here" in Explorer.** `cash --explorer-menu` adds it to the menu of a
  directory and of the empty space inside one (on Windows 11 under "Show more options"):
  Windows Terminal with the cash profile, there. `cash --remove-explorer-menu` takes it
  away; `scoop uninstall cash` does too.
- **.sh scripts open with cash.** `cash --associate-sh`: a double-click on a `.sh` runs
  it in cash, or, where Git for Windows has `.sh`, cash is in its "Open with" menu.
  `cash --remove-sh-association` takes it away; `scoop uninstall cash` does too.
- **Tool links on PATH.** `cash --link-tools --add-to-path` makes `ls.exe`, `sort.exe`,
  `sed.exe` and every other bundled tool a program on `PATH`, so editors, `make`, `npm`
  and scripts outside cash can run them. `cash --unlink-tools` removes them. `help which`
  says how a builtin answers to a path.
- **Icons in `ls --icons`.** They need a Nerd Font in the Terminal profile:
  `scoop install nerd-fonts/CascadiaMono-NF`, then `cash --terminal-profile` again, which
  picks the font up.
- **Completions with descriptions** for git, winget, docker and 700 more commands:
  `scoop bucket add extras`, then `scoop install extras/carapace-bin`. Nothing else to
  configure.
- **An SSH agent.** Git Bash ships its own `ssh-agent`; cash uses the OpenSSH that comes
  with Windows, whose agent is a service. Once, in an administrator's PowerShell:
  `Set-Service ssh-agent -StartupType Automatic; Start-Service ssh-agent`. Then `ssh-add`
  keeps your key for every window, and Git for Windows uses it once `git config --global
  core.sshCommand "$SYSTEMROOT/System32/OpenSSH/ssh.exe"` has run in cash.

## Upgrading

`scoop update cash`. Scoop refuses to replace a program that is running; with a cash
window open, either close it or let Scoop go ahead, once:

    scoop config ignore_running_processes true

With that set, Scoop still prints a warning and a table of the cash processes it found
before it goes on: the window you typed `scoop update` in is one of them. The open windows
keep running the old `cash.exe` until they close; new tabs get the new one. Scoop keeps
the old versions on disk; `scoop cleanup cash` removes them.
