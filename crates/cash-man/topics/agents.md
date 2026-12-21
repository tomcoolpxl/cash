---
title: AI agents and other shells: calling cash
summary: How an AI agent, or a command line in another shell, should start cash so quoting and paths survive.
see: paths winpath shopt
---
An AI agent usually runs commands through a shell tool of its own (Git Bash in Claude
Code on Windows, PowerShell in others) and starts cash from there. Two shells then read
each command, and the rules below keep that from going wrong. Give them to the agent:
`cash help agents` prints this page, and an instructions file can include it (in
Claude Code's `CLAUDE.md`, `@` followed by this file's path in a checkout of cash's
source, `crates/cash-man/topics/agents.md`).

## cash as Claude Code's Bash

Claude Code on Windows can run its Bash tool in cash itself, so that only cash reads
each command and none of the rules below apply. It takes the shell that
`CLAUDE_CODE_GIT_BASH_PATH` names, but only a file called `bash.exe`; it passes a
`cash.exe` over for Git Bash. Both installers make `current\agent\bash.exe`, a link to
cash in a directory that is not on PATH; `cash --agent-bash` makes one beside any other
`cash.exe` and prints the line for `~/.claude/settings.json`, with its own path:

    "env": { "CLAUDE_CODE_GIT_BASH_PATH":
             "C:\\Users\\me\\scoop\\apps\\cash\\current\\agent\\bash.exe" }

The Claude desktop app reads the same file, but a `CLAUDE_CODE_GIT_BASH_PATH` already in
Windows' environment wins over it, so leave it out of there. Start Claude Code (or the
app) again after the change. Its commands then run as `bash.exe -c` login
shells: `~/.bash_profile` or `~/.profile` is read, so keep anything that prints or waits
for a key out of them, or behind `[[ $- == *i* ]]`.

Claude Code starts its shell with no console. On Windows 11 24H2 and later cash then
makes itself a console without a window just before it starts its first program, and
the programs it starts share it, as Git Bash's runtime does, so no console window
flashes up for each one; a command of builtins alone makes none. Nobody sees that
console: a program that asks on it (a password prompt, `pause`) waits until the tool's
timeout ends it, and `/dev/tty` there is no terminal, as in a process without one. On
an older Windows each console program still opens a window of its own.

## The short version

Rules for an agent that runs commands in cash:

- cash is Bash 5.3 for Windows: write Bash, not PowerShell or cmd.
- Write anything longer than one simple line to a `.sh` file with your file tool, and
  run `cash FILE.sh ARGS`. Only cash reads a script file, so its quoting is Bash's.
- For a one-liner, use single quotes: `cash -c '...'`, from Git Bash or PowerShell 7.3
  and later. Never double quotes: the calling shell expands `$var`, `$?`, `$(...)` and
  backticks in them before cash sees the text. From cmd or Windows PowerShell 5.1, use
  a script file.
- Write paths as `C:/Users/me`, with forward slashes. A backslash path works only
  quoted, `"C:\Users\me"`; unquoted, `C:\Users\me` reaches the command as `C:Usersme`,
  as in Bash.
- `/c/Users/me`, `/tmp` and `/dev/null` work in redirections, `cd` and cash's own
  commands, but a Windows program (`python`, `node`, `dotnet`) gets them as written
  and cannot open them: give it `C:/Users/me`.

## Two shells read a `cash -c` line

The shell that starts cash reads the command line first, with its own quoting:

- Git Bash: double quotes expand `$x`, `$?`, `$(...)` and backticks, and drop the
  backslash before `$`, `"`, `\` and a backtick. Single quotes pass the text as written.
- PowerShell 7.3 and later: double quotes expand `$x` and `$(...)`, and a backtick is
  PowerShell's escape. Single quotes pass the text, double quotes inside it included.
- Windows PowerShell 5.1: a double quote inside an argument breaks it apart, so
  `cash -c 'cd "C:\Program Files"'` reaches cash in pieces. Use a script file.
- cmd: a single quote is no quote, so `cash -c 'echo hi'` hands cash `'echo` alone.
  Double quotes pass `$` as written but expand `%NAME%`.

From Git Bash, where `x` is not set:

    cash -c "x=1; echo $x"      # an empty line: Git Bash's $x
    cash -c 'x=1; echo $x'      # 1

A script file avoids all of it, from every shell: cash alone reads it.

## Paths in a script and in `cash -c`

At the interactive prompt, `shopt winpaths` keeps an unquoted backslash path, so one
pasted from Explorer works. A script and a `-c` line follow Bash, where the backslash
is the escape character, and `cd` says so when it fails:

    cash -c 'cd C:\Windows'     # cd: C:Windows: No such file or directory
    cash -c 'cd C:/Windows'     # works
    cash -c 'cd "C:\Windows"'   # works

`shopt -s winpaths` at the top of a script turns the prompt's reading on there too.

## Paths for Windows programs

Git Bash rewrites an argument such as `/c/me/data.csv` to `C:\me\data.csv` when it
starts a Windows program. cash never rewrites arguments; it warns instead, and
the program gets the path as written:

    python report.py /c/me/data.csv     # python cannot open it
    python report.py C:/me/data.csv     # works

One spelling written for Git Bash is taken as it means there: `cmd //c echo hi`. Windows'
own cmd gets its switches up to `/c` or `/k` with one slash, as MSYS hands them over;
cmd has no `//c`, and would wait at its prompt. The command after them goes as written.

`winpath -w PATH` converts a path to backslashes on purpose, for a tool that needs them.
`shopt -s unixpaths` makes cash spell and hand over paths as Git Bash does, for a script
written for it (`cash help paths`).
