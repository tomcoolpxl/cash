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
cash, and both can point Claude Code at it: the setup has the option "Use cash as Claude
Code's Bash", on by default when Claude Code is on the machine, and `winget install` and
the Scoop install do it by themselves when Claude Code is there.

The `agent` directory holds `sh.exe` too. It is not on Windows' PATH, but cash puts it
first on its own as it starts, when it is not on PATH yet, so a program started from cash
(`node`, `make`) that looks on PATH for `sh` or `bash` gets cash; a PATH a parent
arranged, or a startup file reorders, stays as given. From PowerShell, `bash` is still
WSL's. So it is for a program that leaves the search to Windows, which looks in System32
before PATH: in Python, `subprocess.run(["bash", ...])` gets WSL's, as it does from Git
Bash, and `subprocess.run([shutil.which("bash"), ...])` gets cash.

`cash --claude-code` does it at any time: it makes the link if needed and sets
`CLAUDE_CODE_GIT_BASH_PATH` in the `env` block of `~/.claude/settings.json` (or of
`settings.json` in `CLAUDE_CONFIG_DIR`), leaving the rest of the file as it is, and prints
a value it replaces. A file that is not strict JSON is left alone, with the line to paste.
`cash --remove-claude-code` takes the setting out again, only when it names a cash link;
uninstalling cash does that too.

To edit the file yourself, `cash --agent-bash` makes both links beside any other `cash.exe`
and prints the line for `~/.claude/settings.json`, with its own path:

    "env": { "CLAUDE_CODE_GIT_BASH_PATH":
             "C:\\Users\\me\\scoop\\apps\\cash\\current\\agent\\bash.exe" }

The Claude desktop app reads the same file, but a `CLAUDE_CODE_GIT_BASH_PATH` already in
Windows' environment wins over it, so leave it out of there; `cash --claude-code` says
when it finds one and leaves it. Start Claude Code (or the app) again after the change.
Its commands then run as `bash.exe -c` login shells: `~/.bash_profile` or `~/.profile` is
read, so keep anything that prints or waits for a key out of them, or behind
`[[ $- == *i* ]]`.

Claude Code starts its shell with no console. On Windows 11 24H2 and later cash then
makes itself a console without a window just before it starts its first program, and
the programs it starts share it, as Git Bash's runtime does, so no console window
flashes up for each one; a command of builtins alone makes none. Nobody sees that
console: a program that asks on it (a password prompt, `pause`) waits until the tool's
timeout ends it, and `/dev/tty` there is no terminal, as in a process without one. On
an older Windows each console program still opens a window of its own.

### Heredocs are refused there

When cash is Claude Code's Bash, a command that holds a heredoc (`<<` or `<<-`, in the
command itself or in a `$(...)` inside it) is not run. cash prints one line on standard
error, `cash: a here-document (<<) is not allowed in an agent's command: write the text
to a file with your file tool and pass its path, as in `git commit -F message.txt` or
`python script.py``, and exits with status 2, before anything of the command has run.

Why: an agent's whole command travels as one `-c` string, and a heredoc inside it is the
one Bash construction that keeps going wrong there, however the rules are written. A
quote in its body (`it's`) breaks the quoting around it, so the command fails with
"unexpected EOF"; a PowerShell here-string typed by habit (`@'` on one line, `'@` on a
later one) is Bash to Bash, so the text goes through with a stray `@` line at each end
and the command exits 0, as a commit message did; and a command cut off in transit ends
inside the heredoc, where Bash runs what it has and warns. The file an agent writes with
its file tool arrives whole and quoted by nobody, so the rule is: the text goes in a
file, the command gets the file's path. A here-string (`<<<`) is allowed: it is one word
on one line, with no end tag to find.

Under the same guard, a PowerShell here-string is refused with a line that names it,
instead of running; and a command that ends inside a quote, a `$(` or an unfinished
`if`, `{` or `(` is refused whole: Bash's own message names what is open, and a second
line says the command may have arrived cut off and that nothing of it was run. (Windows'
limit on a command line is 32 767 characters; the 8 KB cut reported for Claude Code on
Windows is MSYS2's, and cash takes a `-c` command whole up to Windows' limit, where the
start of the process fails loudly instead.) Without the guard, Bash and cash run the
lines before the broken one.

The guard is the read-only `shopt agentguard`: on only for a `-c` command run as
`agent\bash.exe`, by its path, that no cash started, so a script file the agent runs
(`bash.exe FILE.sh`), a `bash -c` inside such a script or from a program that finds `bash`
on PATH, a function from a sourced file, the prompt and a plain `cash -c` keep their
heredocs. `CASH_AGENT_GUARD=1` in the environment turns it on for any `-c` command (for
another agent that runs `cash -c`), `CASH_AGENT_GUARD=0` turns it off, as in Claude Code's
`settings.json`:

    "env": { "CASH_AGENT_GUARD": "0" }

## The short version

Rules for an agent that runs commands in cash:

- cash is Bash 5.3 for Windows: write Bash, not PowerShell or cmd.
- Write anything longer than one simple line to a `.sh` file with your file tool, and
  run `cash FILE.sh ARGS`. Only cash reads a script file, so its quoting is Bash's.
- Never a heredoc or a PowerShell here-string in a command: a text (a commit message, a
  script) goes in a file with your file tool, and the command gets its path (`git
  commit -F message.txt`, `python script.py`). As Claude Code's Bash, cash refuses them.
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
