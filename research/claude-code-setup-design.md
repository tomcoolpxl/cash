# Claude Code as a setup option

Written 2026-12-30, after the agent guard (2.7.0). Status: built the same day; the record of
what was built is in `docs/decisions.md` and `docs/DONE.md`.

## The gap

Both installers make `current\agent\bash.exe`, the link Claude Code takes cash by, on every
machine: the setup runs `--install-finish`, which makes it, and the Scoop manifest runs
`cash --agent-bash` in `post_install`. Neither touches Claude Code's own settings. The one
line that connects the two, `CLAUDE_CODE_GIT_BASH_PATH` in the `env` block of
`~/.claude/settings.json`, is only printed by `cash --agent-bash` for the user to paste, and
`help agents` is the only place that says so. The portable offer asks about PATH, the
Terminal profile and the tool links, not about Claude Code. So a user who installs cash and
Claude Code gets Git Bash as the agent's shell unless they find the page.

## What the other agents offer

The option can only be as wide as the agents that take a shell setting, and today that is
Claude Code alone.

- Claude Code reads `CLAUDE_CODE_GIT_BASH_PATH` from the environment or from an `env` block
  in a settings file, takes the file only by the names `bash.exe`, `sh.exe`, `bash` or `sh`,
  and since 2.1.219 ignores a path that does not exist instead of exiting. The Windows setup
  page gives the `settings.json` form as the way to set it. The CLI, the VS Code extension and
  the desktop app all read the same `~/.claude/settings.json`; the extension has no setting
  of its own for the path. The desktop app's launch environment wins over the file, which is
  why `help agents` says to keep the variable out of Windows' environment.
  (https://code.claude.com/docs/en/setup, https://code.claude.com/docs/en/env-vars,
  https://code.claude.com/docs/en/vs-code-settings)
- Settings files are strict JSON: a comment or a trailing comma is a settings error at the
  next start. There is no `claude config set` for `env`; `/config key=value` works only inside
  a session and only for a short list of options. A script has to edit the file.
  (https://code.claude.com/docs/en/settings)
- OpenAI Codex runs PowerShell on Windows with no setting for another shell; a Git Bash
  option is an open request (https://github.com/openai/codex/issues/16717). GitHub Copilot
  CLI has no setting either (https://github.com/orgs/community/discussions/189318), nor
  Cursor's agent CLI
  (https://forum.cursor.com/t/agent-cli-on-windows-no-way-to-configure-shell-hardcoded-to-powershell-no-shell-flag-or-config-option/151858),
  nor Kiro (https://github.com/kirodotdev/Kiro/issues/9537). Gemini CLI runs cmd or
  PowerShell by release (https://www.geminicli.com/docs/tools/shell).

So the option is "cash as Claude Code's Bash", built so that a second agent is one more
entry (a name, how to detect it, how to write its setting) when one of them gains a shell
setting.

## How other installers write into settings.json

Tools that install themselves into Claude Code (hooks, mostly) share a pattern: refuse a
file that is not valid JSON or whose top level is not an object; merge into the existing
file instead of writing it anew; mark or recognise their own entries, so a later run
replaces only those and an uninstall removes only those; be idempotent. Examples are
pixtuoid's installer (https://docs.rs/crate/pixtuoid/0.7.0/source/src/install/claude.rs),
agentjit's hooks package (https://pkg.go.dev/github.com/agent-jit/agentjit/internal/hooks)
and spool's (https://docs.rs/spool-memory/0.2.3/src/spool/installers/claude.rs.html).

cash already does the same to Windows Terminal's `settings.json` in `terminal_profile.rs`:
a text-level edit that leaves the rest of the user's file byte for byte, written to a file
beside it and renamed over it, following a symbolic link to the real file. The Claude Code
edit follows that code, not a JSON library that would reformat the file.

## The design

One command does the work, and the installers, the Scoop manifest and the portable offer
call it. The command, `cash --claude-code`, makes `agent\bash.exe` if needed (what
`--agent-bash` does today) and then sets `CLAUDE_CODE_GIT_BASH_PATH` in the `env` block of
the user settings file to `current\agent\bash.exe`, the path that follows upgrades. The
settings file is `%USERPROFILE%\.claude\settings.json`, or `CLAUDE_CONFIG_DIR\settings.json`
when that variable is set, as Claude Code reads it.

- No file: write `{ "env": { "CLAUDE_CODE_GIT_BASH_PATH": "..." } }` and nothing else.
- A file without `env`: insert an `env` object after the opening brace.
- An `env` without the key: insert the key as its first member.
- The key with another value: replace the value. The option being chosen is the consent to
  move Claude Code from Git Bash to cash; the old value is printed so it can be put back.
- The key with this value already: say so, change nothing.
- A file that is not strict JSON, or not an object at the top: refuse, name the file, print
  the line to paste, exit 1. The installer step is not a reason to fail the install.
- Written as `terminal_profile::replace_file` writes: whole or not at all, through a link.
- `CLAUDE_CODE_GIT_BASH_PATH` in Windows' user or machine environment wins over the file for
  the desktop app. The command then says so in one line, with the value it found, and
  leaves it: taking a variable out of a user's environment is theirs to do, as the Scoop
  installer and the setup never remove what they did not put there.

The reverse, `cash --remove-claude-code`, takes the key out of `env` only when its value is
a cash agent link (a path ending in `\agent\bash.exe`), takes `env` out when that leaves it
empty, and leaves the file alone otherwise. `--install-remove` and Scoop's `uninstaller`
run it, so an uninstall leaves no path to a program that is gone. Claude Code since 2.1.219
would only log a debug warning and fall back to Git Bash, but a dangling setting is a
dangling setting.

Detection: Claude Code is on the machine when the settings directory exists, when `claude`
is on PATH, or when `%USERPROFILE%\.local\bin\claude.exe` (the native install) exists. The
desktop app and the VS Code extension both make the `.claude` directory on first run.

Where it is offered:

- The setup gets a task, "Use cash as Claude Code's Bash", in a new group "AI agents:",
  checked when Claude Code is detected and unchecked when it is not; it runs
  `--claude-code`, and the unchecked task runs nothing (a user who unticks it keeps what
  they have, as with the Explorer menu). `/TASKS=claude` selects it in a silent install, so
  `winget install` on a machine with Claude Code sets it up, and one without is left alone.
- Scoop's `post_install` runs `cash --claude-code --if-installed`, which does the edit only
  when Claude Code is detected and is silent otherwise; the manifest's `notes` names
  `--remove-claude-code`. Scoop has no install options, so detection stands in for the
  tick box.
- The portable offer asks a fourth question, "Point Claude Code at cash as its Bash?
  [y/N]", only when Claude Code is detected, and a yes runs the command.
- `--install-finish` runs the edit again when the key already holds a cash agent link, so a
  move from a Scoop install to the setup, or the reverse, follows: the same rule the
  Explorer menu and the `.sh` association use ("written again when an earlier install made
  it").
- `help agents`, `help installing` and the README describe the option and the two commands;
  `--agent-bash` keeps printing the line to paste, for a user who wants to edit the file
  themself.

Not in this design: writing `CASH_AGENT_GUARD` (the guard is on by itself for the link),
a project-level or managed settings file (Claude Code reads the user file for this, and the
other levels are a team's), and any agent without a shell setting.

## The decisions

Where the option lives: everywhere, and the setup task is on by default when Claude Code
is detected and off when it is not (the user's picks, 2026-12-30). The other two decisions
were taken as recommended, the user being away from them: a variable in Windows'
environment reported and left, an existing value replaced and the old one printed. The
alternatives that were on the table:

- Where the option lives: everywhere (setup task, Scoop post-install on detection, the
  portable offer, the command), or the setup task and the command only with Scoop printing
  a note, or the command alone with the pages pointing at it.
- Default of the setup task: on when Claude Code is detected, off otherwise (recommended);
  or always off; or always on, which would create `~/.claude/settings.json` on a machine
  without Claude Code.
- A variable in Windows' environment: report and leave it (recommended), or offer to remove
  the user-level one in the portable offer and the command's output.
- The existing value: replace it and print the old one (recommended), or keep a value that
  is not a cash path and print the line to paste.
