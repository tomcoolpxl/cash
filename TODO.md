# To do

Everything found while working on cash that is not done yet, in one list, and the plan
for working through it. What is done, phases and findings, is in docs/DONE.md.

## How this is worked
- **One session, one item at a time, in the order below.** No further worktrees and no
  spawned sessions: what is found on the way is added to the phase it belongs to, or to
  the end, not started beside it.
- **The user picks the items** (2026-10-17): before items are started, they go to the
  user as a pick list, each with what it fixes, the danger of leaving it and the size of
  the work. The phase is what the user picked.
- **Per item:** reproduce it (the code has moved since the item was written down),
  compare with Git Bash 5.3, fix it with a test that fails without the fix, and commit.
  A done item moves to docs/DONE.md in the same commit, as it was written down.
- **Per phase:** `cargo fmt --all`, `cargo clippy --workspace --all-targets`, the full
  nextest run (`--profile full --retries 0`, both lanes); then `main` is brought up to the branch and pushed,
  the phase is released once CI is green, and a short report is written. The next phase
  starts once the user has picked its items. The work stops only for a decision marked **yours** below, or
  for a release whose CI fails.
- **Releases:** each phase ends with a release of its own. A tag is made only after CI
  has passed on the commit (docs/RELEASING.md); the releases so far are in docs/DONE.md.
- An item says what was seen and what Bash does; a cause only where it was looked for.
  Longer notes on a thing that stays open belong in `docs/open-issues.md`.

---
## This phase (2026-12-21, after 2.5.6)

Picked by the user from pick lists on 2026-12-21, in this order. Done so far, in
docs/DONE.md: jiff 1.1.1, `read -N` in a C locale, `hash` under a relative `PATH`
entry, VS Code's marks, `agent\bash.exe` for Claude Code, `Usage: tac-usage`, sed,
tail, cp, sort, split, bc, awk, diffutils, 7z, reedline and coreutils 0.13.

1. **cash as Claude Code's Bash**: done, with Scoop's `post_install` (docs/DONE.md).
2. **The #28 upstreams**: done, all of them (docs/DONE.md).
3. **A console window flashed for every program** cash ran as the Claude desktop app's
   Bash (the user, 2026-12-21): done, a console without a window (docs/DONE.md).

## The phase before (2026-11-01, done, released as 2.5.0)

Picked by the user from a pick list (docs/decisions.md, "The phase after 2.4.0"), in
this order, all in docs/DONE.md: sevenz-rust2 0.24.2's hardening ported to cash's 7z
(the header checks, fallible allocation, errors that do not allocate; its other fixes
cash's own reader, writer and extraction already had, now with tests); gawk 5.4.0's own
test suite run against cash's awk, which fixed six differences (sub's backslashes by
gawk's rules, substr's start below 1, fields past NF and empty fields as the null
string, a backslash before a CRLF in a string or a regex, program files read as bytes,
the file of `getline <` ending before a concatenation) and left 273 of its tests as a
corpus case, the 146 others being gawk's own extensions, wording and three edges; D31
narrowed so that a name all in lower case is never read in another case; and a corpus
round of tfenv, log4sh, bash_ini_parser and bats-detik, which found no new difference.
Left, under "Found along the way": gawk's extensions cash's awk has none of.

## The phase before (2026-10-31, done, released as 2.4.0)

Picked by the user from a pick list (docs/decisions.md, "The phase after 2.3.2"), in
this order, all in docs/DONE.md: parking_lot 0.13 taken on main by hand (its `const_*`
constructors went) and Dependabot's two stale pull requests updated onto main; the
winget submission answered at 2.3.2 with the manifest schema version the repository
takes; `exit N` in a function the `EXIT` trap calls, which ended the shell with 0; a
line typed before `read -t` ran out, kept for the next read as a terminal keeps it;
POSIX `TZ` rules with daylight saving in the shell's own times (`date` had them); and a
corpus round of git-secrets, pyenv-virtualenv, jenv, goenv, neofetch and shdoc. Found
and fixed on the way: an awk function ending in an `if` that holds a `return` ran past
its end, awk refused a backslash before CRLF and its `.` matched no newline, a
directory's read-only attribute made `-w` false and `rm -rf` fail, `rm link` removed
no link to a directory, and a `TMP` in Unix spelling lost every here-string of a cash a
cash started. Left, under "Found along the way": a lowercase `${!name}` reading an
environment variable (D31).


## The phase before (2026-10-31, done, released as 2.3.2)

Picked by the user from a pick list (docs/decisions.md, "The phase after 2.3.1"), in
this order, all in docs/DONE.md: the Dependabot bumps taken on main (lzma-rust2 0.24 and
rstest 0.28; parse_datetime stays with uu_date, and dependabot.yml says so); `kill %1`
on a console job that ignores its Ctrl-Break, terminated after a second now, not five;
Windows Console's font after a PowerShell, which Windows PowerShell 5.1 switches to the
raster one in a UTF-8 console, and cash puts back at the next prompt; a corpus round of
bash-git-prompt, basher, n and fzf's shell integration (bashly's generated scripts are
not in its repository); the repository topics, a security policy, a code of conduct and
two issue forms; and job control off in an interactive cash run through pipes, with a
finished job kept for `jobs` after a plain `wait`. Found and fixed on the way: `complete
-p`'s option order, `type -p` of a carried tool, and a program started after the shell's
directory was deleted. Left, under "Found along the way": `exit N` in a function the
`EXIT` trap calls.

## The phase before (2026-10-30, done, released as 2.3.1)

Picked by the user from the stock-taking of 2026-10-30 (docs/decisions.md): the socket
state `ss` and `lsof` read on this machine, found making the README's clips (Windows 11
26H2 reports a listener's state as 0 or a connection's; a TCP row without a peer is a
listener now, in docs/DONE.md); cash on Scoop's Extras bucket (left waiting: its request
form needs 100 stars, docs/listings.md); the upstream changes of issue 14 (`cmp -b`'s
padding ported, the rest already as GNU has it, upstreams.toml); and Show HN and Reddit
drafts for the user to post (docs/announcements.md). On the way: the README's one-binary
pitch and the package descriptions, and the ports clip rendered again with 2.3.1.

## The phase before (2026-10-24, done, released as 2.2.0)

Picked by the user: the raw escape codes before the first prompt in Windows Console;
PowerShell's `& script.ps1`; items 2 and 5 of the Git Bash comparison below (cash's
prompt when none is set, with Git's states; the small defaults); with `cash doctor`
naming Scoop and git first, asked for on the way. In docs/DONE.md.

## The phase before (2026-10-23, done, released as 2.0.0)

`figlet` (research/figlet-design.md, D84): figlet 2.2.5 and toilet 0.3 in one builtin
on the new `cash-figlet` crate, with cash's colour pack, a font picker, pixel and Windows
fonts, DEC double-size lines and TheDraw fonts; the sixel image mode dropped. In docs/DONE.md.
Released as 2.0.0, a milestone and not a breaking change.

## The phase before (2026-10-23, done, released as 2.1.1)

The interpreter's dispatch (D86, research/interpreter-dispatch.md), the user's pick for the
rest of the slowdown since 1.39, with the simple-command fix (e9529401): faster than 1.39
on every interpreter workload. The one-command pipeline path was left, with the reason
in the research file. In docs/DONE.md.

## The phase before (2026-10-23, done, released as 2.1.0)

Picked by the user from the Git Bash comparison below: items 1, 3 and 4 there (Git
completion, `~/.inputrc`, Start menu and Explorer), with the starter's help hint the
user asked for on the way. In docs/DONE.md.

## Found comparing with Git Bash's own setup (2026-10-23), items 2 and 5 not picked

What Git for Windows 2.55 sets up out of the box (`/etc/profile`, `profile.d/*.sh`,
`bash.bashrc`, `/etc/inputrc`) that cash lacks. Git itself stays a separate program: none
of this is about taking git into cash. cash is ahead on history, `ls` colours and icons,
the Terminal profile and shell integration, and needs no winpty.

1. Git completion out of the box: done, in docs/DONE.md.
2. Reaching Git Bash users: the prompt done, in docs/DONE.md.
3. `~/.inputrc` read: done, in docs/DONE.md.
4. Start menu and "Open cash here": done, in docs/DONE.md; the user tried the right-click
   (2026-10-23: works). At the release that carries it, the bucket's hooks and notes get
   `scripts/sync-bucket.py` (docs/RELEASING.md step 7).
5. The small ones: done, in docs/DONE.md. `LANG` stays unset where no locale variable is set
   (the user, 2026-10-24), under "Decided" below.

## The phase before (2026-10-23, done, released as 1.50.0)

The small leftovers (docs/decisions.md, "The phase after 1.49.0"), each checked against Git
Bash 5.3 first: `find /dev/null`, a RETURN trap after a `.` that cannot open its file,
`eval` of a multi-line alias that unaliases itself, GLOBIGNORE with `:` inside brackets.
Then a corpus round of makeself, dehydrated, oh-my-bash and nb. Done, in docs/DONE.md, with
`find -links`, tar's whole records, `command -v`'s path for a carried tool, `tput` for a
dumb terminal and a script waiting for its jobs inside cash (the user's picks); left,
below: job control in an interactive cash with no console.

## The phase before (2026-10-23, done, released as 1.49.0)

From "Found by the corpus round after 1.41.0" below (docs/decisions.md, "The phase after
1.48.0"), each checked against Git Bash 5.3 first: **Traps, signals and jobs** whole;
the small items of **Scripts refused that Bash runs**, **Globbing and conditionals**,
**Starting cash** and **Builtins, small**; and the restricted shell. Done, in docs/DONE.md,
with a `$BASHPID` for each copy of the shell (docs/decisions.md) and F1 naming `man`; left,
below: a RETURN trap after a `.` that cannot open its file, a `set -m` script's finished
jobs before `wait`, GLOBIGNORE inside brackets and `find /dev/null`.

## The phase before (2026-10-22, done, released as 1.48.0)

The small leftovers (docs/decisions.md, "The phase after 1.47.0"), each checked against Git
Bash 5.3 first: `(( A[\$k]++ ))` expanding `$k`, the two nameref cases, an unquoted
`${v-$@}` with `IFS=:`, a read-only assignment reported at line 1 of a script,
`declare -f` of `$( )` and `elif`, history numbers after HISTSIZE, `-ec -c`. Done, in
docs/DONE.md, with `declare -f` words over lines, `set -H` in scripts, traces of lists,
`shopt -o`'s width and stable listing orders found on the way; left, below: the
nameref warning's count and `${v-$@}` under odd IFS values.

## The phase before (2026-10-21, done, released as 1.47.0)

Three themes (docs/decisions.md, "The phase after 1.46.0"), in this order, each item checked
against Git Bash 5.3 first. Done, in docs/DONE.md, but for what is left under the themes
below: an alias in `$(...)` read in POSIX mode, and `-ec -c`. `#!/bin/sh` running in
POSIX mode was put to the user and kept (docs/decisions.md).

1. The leftovers of the themes done: arithmetic (single quotes, assignment's precedence),
   associative keys holding `]`, `[i]+=v` in a list, `${#/}`, the `EOF)` warning, the
   small builtins left (`hash -p`, `declare -f -a`, more usage errors), `set -a` with
   `declare`, `set -u` in `$(( a[0] ))`, `exec 0<file` in a script read from stdin.
2. Starting cash: `+B`, `+o braceexpand`, `-O badopt`, SHELLOPTS and BASHOPTS from the
   environment, `exec -a name` and BASH_ARGV0 as `$0`, the script operand on PATH, a
   renamed cash running `#!/bin/sh` with itself.
3. POSIX mode: POSIXLY_CORRECT, a special builtin's error, cash started as `sh`, `set
   -e` in a command substitution, a special builtin before a function of its name,
   aliases in `$(...)`, literal single quotes in `"${v-word}"`.

## The phase before (2026-10-21, done, released as 1.46.0)

The parser's remaining list (docs/decisions.md, "The phase after 1.45.0"), each item checked
against Git Bash 5.3 first, cheapest first. Done, in docs/DONE.md: 1, a trailing backslash
(backslash-newline inside backquotes was found to be as Bash has it); 2, `case x in
esac)` and loop names that are none; 3, text right after a list's `)` (a syntax error in
a list was found to end the line as Bash's does); 4, here-documents, but for the `EOF)`
warning (below); 5, `${ cmd; }`; 6, aliases: `foo>&2` was found to be as Bash has it,
and the self-unaliasing one is left (below); 7, functions printed that did not read back;
8, a syntax error inside `$(...)`, but for the end found twice (below).

## The phase before (2026-10-21, done, released as 1.45.0)

Taken as recommended while the user was away, as the user asked (docs/decisions.md, "The phase
after 1.44.0"); the user may change it. The small builtins, each against Git Bash 5.3, in
this order. Done, in docs/DONE.md: 1, `help` of the reserved words, and a plain word as a
prefix; 2, `complete -p`'s `!` and `compgen -V`'s name; 3, the usage errors; 4,
`history` with history off, `-d` ranges and `-p` failures; 5, `declare -f +r`.

## The phase before (2026-10-21, done, released as 1.44.0)

Taken as recommended while the user was away, as the user asked (docs/decisions.md, "The phase
after 1.43.0"); the user may change it. In this order. Done, in docs/DONE.md: 1, conditionals
(`=~` with a quoted part, `[[ -t X ]]`), but for `['a]']` (below); 2, globbing, but for
the few below; 3, `touch` going on past an operand it cannot touch; 4, the last phase's
small leftovers, `read -n -1` and `eval` and `source` holding their redirections, but for
`[i]+=v` in a list (it needs the list's words to carry `+=`, which they do not) and a key
holding `]` for `[[ -v A[$k] ]]` (both below).

## The phase before (2026-10-21, done, released as 1.43.0)

The user's pick from the themes below (docs/decisions.md, "The phase after 1.42.0"), in this
order. Done, in docs/DONE.md: 1, loop control (`break`, `continue`, `return`, `exit`); 2,
`read` with a mixed IFS and escapes, and `mapfile -d ''`; 3, `exec` and the redirection
state, but for `exec 0<file` in a script read from standard input (below); 4, `fc -0`, and
a script's history written as it ends; 5, the parser's cheapest subset; 6, readonly and
prefix assignments, `declare -g`; 7, `printf` but for a `TZ` with daylight-saving rules
(below); 8, expansion edge cases, but for the few below; 9, arrays and namerefs, but for
the few below.

## The phase before (2026-10-20, done, released as 1.42.0)

The user's pick after 1.41.0 (docs/decisions.md, "The phase after 1.41.0"):

1. another corpus round, of sources the user picked: GNU Bash's own test suite, modernish's
   self-test, bash-it with its bats tests, and acme.sh's offline helpers (the downloads
   approved with the pick).

## Found by the corpus round after 1.41.0 (2026-10-20), not yet picked

Bash 5.3's own test suite (`tests/*.tests` against Git Bash 5.3, triaged by hand into
cash's bugs, Windows-caused differences and wording), modernish's self-test under cash, and
bash-it's bats files under `unixpaths`. Fixed in the round itself: the export listing of
Windows names that are no identifiers, `set -a` for every kind of assignment and for
functions, a function defined again keeping its attributes, `$BASH`, an inherited
`OLDPWD`, `alias` in POSIX mode, a subscript expanded twice (a command substitution in a
value ran), `history N` panicking, `#!/c/...` interpreters, `find -mmin` and its kin,
`getopts` taking `-h` for its own, `cash -ce`, `kill -sHUP`, a leading `~` or `#` left
unquoted by `set`, `printf %q` and `declare -p`, and `**/**` giving the directory's own
path. The rest, by theme:

**Scripts refused that Bash runs (parser)**
- The end of a `$(...)` is found twice, by the tokenizer and again by the word parser,
  each with its own `case` scan; one scan shared by both would end the mismatches (none
  known now). A syntax error in a backquoted substitution is said without Bash's
  `command substitution:` before it.
- An unterminated `$(` in a here-document is said as "failed to parse word" (Bash:
  "unexpected EOF while looking for matching `)'").

**Assignments, declarations, readonly**
- Namerefs: a reference named as its target in a function warns once (Bash: twice more
  each time it is used; only the count of warnings differs).

**Expansion and quoting**
- An unquoted `${v-$@}` is split as `$@` is (Bash, 2026-10-22: one word joined with
  spaces under `IFS=:`, the words kept whole under `IFS=': '`, a leading space under
  `IFS=x`; no one rule found). A quoted `"${v-$@}"` is as Bash has it.
- `${x@P}`: `\v` is cash's version, `\s` the script's name (by design).
- Bytes that are not UTF-8 become U+FFFD (`$'\xff'`, `read`, `%q`, `$(...)`), and
  `$'\U'` above U+10FFFF.

**Traps, signals and jobs**: done, in docs/DONE.md (the phase after 1.48.0; the two
left over, job control through pipes and a job finished before a plain `wait`, in the
phase after 2.3.1).

**printf, and times**
- Widths and precisions above INT_MAX, and `%(abde)Z`'s warning, are said otherwise.

**POSIX mode**
- An alias inside `$(...)` is expanded as the substitution runs, not as it is read
  (Bash in POSIX mode: a function defined before the alias does not see it); it needs
  the substitution's text rewritten as it is parsed, much work for a rare case.

**Builtins, small**
- `eval 'break 1 2'` and its kin inside a subshell end it with 2 where the text was
  sourced or `eval`ed (Bash: 1).
- Printing: associative arrays in sorted order, and `complete -p` by name (Bash: hash
  order for both).

## The phase before (2026-10-20, done)

The user's pick after 1.40.0 (docs/decisions.md, "The phase after 1.40.0"):

1. another corpus round, of sources the user picks: bashdb, bash_unit and bats-file,
   composure, direnv's stdlib: done 2026-10-20 (docs/DONE.md), with `trap` and `kill -l`
   knowing all of Linux's signals (bashdb, D11), `man -w` (direnv), and a process
   substitution's directory written down as one that cannot be entered (bash_unit, D17).
2. a `cd ..` climb that never ends (found in item 1, direnv's `find_up`): under
   `unixpaths`, a climb past a drive's top spells `$PWD` `/` (D83,
   research/root-directory-design.md), after directories that exist only in cash were
   built, weighed and reverted unreleased: done 2026-10-20 (docs/DONE.md).

## The phase before (2026-10-20, done)

The user's pick after 1.39.0 (docs/decisions.md, "The phase after 1.39.0"):

1. the DEBUG trap where Bash runs it (found in the phase before): `[[ ]]`, `(( ))`,
   `for`, `case`, `select`, a function's start and each stage of a pipeline in the shell
   itself; bats-assert's twin then matches Bash: done 2026-10-20 (docs/DONE.md), with
   `extdebug`'s skips, and a trap keeping `PIPESTATUS` and an ignored failure (found in
   it).

## The phase before (2026-10-20, done)

The user's pick after 1.38.0 (docs/decisions.md, "The phase after 1.38.0"):

1. build the `/c/` mode of D82 (research/unix-paths-mode-design.md): a shell option,
   inherited by a child cash; paths shown as `/c/...`; whole-word `/c/...` and
   `--opt=/c/...` arguments, and `HOME`, `PWD` and `OLDPWD`, turned into `C:/...` for
   Windows programs that are not MSYS ones; the corpus's climbing tools and bats-assert run
   unchanged in the mode: done 2026-10-20 (docs/DONE.md), with the bundled tools reading `/c/`
   in either mode (the user's pick, found in it), and five bugs found in it fixed.

## The phase before (2026-10-20, done)

The user's picks after 1.37.0 (docs/decisions.md, "The phase after 1.37.0"):

1. a corpus round and a stress round: nvm as a whole, the bash-completion library,
   pyenv with python-build, and bats-assert with bats-support, the downloads approved by
   the user's pick of the sources: done 2026-10-20 (docs/DONE.md);
2. `type -P` gives a bundled tool as `/usr/bin/NAME` (the user's pick, found in item 1):
   done 2026-10-20 (docs/DONE.md);
3. a design for an opt-in `/c/` mode, in research/, then a pick list: done 2026-10-20 (the user's pick,
   found in item 1): `$PWD`, `pwd` and `HOME` as `/c/...`, and `/c/` arguments turned into
   `C:/` for Windows programs, so that tools climbing to `/` (rbenv, asdf, pyenv, nvm)
   and bats' `load` work. To weigh in it too: `type -P` of a program cash does not carry
   gives its Windows path, under `C:/Program Files` for Git's own (`gawk`), whose space
   splits an unquoted `$(type -P gawk)`, where Git Bash gives `/usr/bin/gawk`
   (`pyenv help`). bats-assert's corpus case is known to differ until then. Designed
   2026-10-20 (research/unix-paths-mode-design.md); the user's picks are D82, to be built
   in the next phase.

## The phase before (2026-10-20, done)

The user's picks after 1.36.0 (docs/decisions.md, "The phase after 1.36.0"), in this order:

1. an `EXIT` trap run by `exit` inside a function: done (docs/DONE.md);
2. another corpus round: todo.txt-cli, git-quick-stats, git-subtree and bash-preexec, the
   downloads approved by the user's pick of the sources: done 2026-10-20 (docs/DONE.md).

## The phase before (2026-10-20, done)

The user's picks after 1.35.0 (docs/decisions.md, "The phase after 1.35.0"):

1. another corpus round: git-prompt.sh, bash3boilerplate and sharness, the downloads
   approved in the same pick: done 2026-10-20 (docs/DONE.md).

## The phase before (2026-10-20, done)

The user's picks after 1.34.0 (docs/decisions.md, "The phase after 1.34.0"), in this order,
each described under "Found along the way" until it is done:

1. `--inherit-fd FD` does nothing: done (docs/DONE.md);
2. a `case` of more than 64 patterns with brackets or extended globs: done (docs/DONE.md);
3. another corpus round: JSON.sh, argbash, asdf's core and bash-oo-framework, the
   downloads approved in the same pick: done 2026-10-20 (docs/DONE.md).

1.34.0 was tagged and not published (its cash.exe went over the size budget); 1.34.1
carried it, with the fix, to Scoop (2026-10-19).

## The phase before (2026-10-19, done)

The user's picks after 1.33.0 (docs/decisions.md, "The phase after 1.33.0"):

1. 1.33.0 published through Scoop: tagged, released, and the bucket's Excavator run
   (2026-10-19);
2. another corpus round: bashunit, git-subrepo and shellspec done (2026-10-19,
   docs/DONE.md); bash-commons left out (it writes through `sudo`). 1.34.0 ended it.

## The phase before that (2026-10-19, done)

The user's picks after 1.32.0 (docs/decisions.md, "The phase after 1.32.0"), in this order,
each described under "Found along the way" until it is done:

1. the three `cd` gaps: done (2026-10-19, docs/DONE.md);
2. `set -o history` in a script: done (2026-10-19, docs/DONE.md);
3. docs/ROADMAP.md section 6 brought up to date: done (2026-10-19, docs/DONE.md);
4. the benchmark tool for all five shells: done (2026-10-19, docs/DONE.md), the comparison
   itself the user's to run;
5. `who`, `pinky` and `users` on Windows' session API: done (2026-10-19, docs/DONE.md);
6. `split --filter`: done (2026-10-19, docs/DONE.md);
7. another corpus round, its sources and their terms put to the user before any
   download: done (2026-10-19, docs/DONE.md).

## The phase before (2026-10-18, done)

The user's picks after 1.27.0 (docs/decisions.md, "The phase after 1.27.0"), in this order.
The phases before, released as 1.22.0 to 1.27.0, are in docs/DONE.md. Item 3 (zstd, parked)
stays open; item 4 (winget) is done (2026-12-03, docs/DONE.md).

After 1.28.0 (docs/decisions.md, "The phase after 1.28.0"): first the four findings picked
to be fixed, as they change pages already written: the case of a Windows variable's
name, uutils' error texts, `cp`'s copy time and the alias read as text (all four done,
docs/DONE.md); then the man batches straight on (step 7), before items 2 to 5.

1. **`man`, cash's own manual** (the user, 2026-10-18): `research/man-browser-design.md`,
   in the steps of its section 7, each ending in a commit:
   1. the pages' model, in the crate `cash-man`: done (2026-10-18, docs/DONE.md);
   2. rendering: done (2026-10-18, docs/DONE.md);
   3. `help` on the new pages: done (2026-10-18, docs/DONE.md);
   4. the browser: done (2026-10-18, docs/DONE.md), with `help`'s short view;
   5. the examples' test: done (2026-10-18, docs/DONE.md);
   6. the first batch of about 20 pages at full depth, and drafts for the rest: done
      (2026-10-18, docs/DONE.md); then a release;
   7. the next batches, about 20 pages each: done (2026-10-19, batches 2 to 10,
      docs/DONE.md); every page is written in full, none is a draft. Released as 1.29.0
      (to batch 4), 1.30.0 (to batch 7) and 1.31.0 (batches 8 to 10).
2. **Document the two spellings a directory takes in `PATH`**: done (2026-10-19,
   docs/DONE.md): `help paths`, `help differences` and spec §4 row 2.
3. **zstd's real levels**: before the switch, its side effects are looked at: the size
   of `cash.exe` (a release stops past 2 MiB more), the port's unsafe translated code,
   and the memory of levels 19 to 22.
   **zstd compresses at ruzstd's fast level only** (parked by the user, 2026-10-17;
   phase 28, 2026-10-07): every level
   `-1` to `-22` gives about zstd's `-1`, larger than zstd's default `-3`. When
   `libzstd-rs-sys` (Trifecta Tech's port of libzstd) has a Rust API, the levels can be
   real; until then the page says so. Looked at again 2026-10-19: `libzstd-rs-sys` is
   still a pre-release (`v0.0.1-prerelease.2`), its encoder the raw c2rust translation
   (Trifecta Tech seeks funding for that cleanup, "Milestone 4: Encoder
   implementation"), with no safe Rust API; parked until it has one.
4. **The winget submission**: done (2026-12-03, docs/DONE.md); `tomcoolpxl.cash` 2.5.3
   is in winget's catalog.
5. **More corpus rounds**: permissively licensed real scripts and cases of cash's own
   on the Bash manual (`tests/corpus/SOURCES.md`). A round done (2026-10-19, docs/DONE.md):
   wait-for-it, shUnit2, shFlags, bashmarks and git-extras, four fixes. A next round
   needs the user's yes for its downloads.

## Left over from finished phases

What the phases now in docs/DONE.md left open, each where its phase says more. Not now
(the user, 2026-10-17): each needs unusual input to matter.

- **7z: a tar name with a lone surrogate** (2026-10-12): a UTF-8-encoded surrogate with
  no partner (`ED A0 80`) stays a lone UTF-16 unit in 7-Zip's listing and extracted
  name; cash's names are Rust strings, so it shows and writes U+FFFD. Pairs (CESU-8)
  are joined, as 7-Zip joins them.
- **Updating a solid encrypted RAR 5 archive without its password** (phase 33): a
  non-solid archive's members are carried as they are, but a solid one's are read back
  and written again, which needs the password.
- **RAR dictionaries above 4 GB** (RAR 7's, phase 33) are not tried.
- **`sudo -E`'s variables through a handle** (phase 35,
  `research/sudo-in-terminal-design.md` section 3 item 4): they still go as `NAME=value`
  words on the started cash's command line (Windows' 32,000 characters for the elevated
  side, 1,024 for the as-user side); an anonymous pipe the started cash takes, as it takes
  the standard handles, would lift the limit.

## Found along the way

- **The machine PATH has an entry with a stray quote** (2026-12-30): `C:\Program Files
  (x86)\Windows Kits\10\Microsoft Application Virtualization\Sequencer"`, from the
  Windows SDK. Go splits PATH honouring quotes, so every entry after it is lost to a Go
  program: VHS said ffmpeg was not installed. `scripts/render-demos.ps1` now drops quotes
  from PATH entries. The quote itself was removed from the machine PATH on 2026-12-30
  (backup in `~/machine-path-backup-2026-12-30.txt`). Not checked: what cash's own PATH
  search makes of an entry like it.
- **render-demos.ps1 still asks for ttyd and chrome** (2026-12-30): VHS 2.0 runs the
  shell itself and draws the text, with no browser; the script's header and its check
  of tools describe VHS 0.12's needs.
- **Test runs opened windows once, and not again** (2026-12-21): the user saw windows
  come and go while the `it` tests and cash-win32's ran, each test alone, under a
  watcher of new visible windows (the bisect of that day): about 50 windows from the
  install hint, installer and `cdh` tests among others. Run again the same way, alone
  and whole, twice, those tests opened none, and so did 90 idle seconds. Not found:
  what made those. (The whole suite's windows, from the console and `kill` tests, were
  found and fixed the same day: docs/DONE.md.)
- **The bash3boilerplate corpus case fails locally, not in CI** (2026-12-21, 2.6.0 the
  same): its templater runs `sed -e "s#\${VAR}#${!VAR}#g"` for every exported variable,
  and here five end in a backslash (`AMDRMSDKPATH`, `SBT_HOME`, `VBOX_MSI_INSTALL_PATH`,
  `PATH`, `PSModulePath`), so the closing `#` becomes `\#`. cash's run prints "sed: -e
  expression #1, char 56: unterminated `s' command" and stops with status 1; Git Bash's,
  with the same values, does not. Not looked into further: whether Git Bash's sed or
  the corpus runner's environment for each shell makes the difference.
- **A program that asks on the console waits unseen under Claude Code** (2026-12-21):
  with the windowless console, a password prompt or `pause` from a program cash runs as
  Claude's Bash waits until the tool's timeout, as under Git Bash; before, its own
  console window showed the prompt. Noted, not fixable without a window.

- **cash's awk has none of gawk's extensions that 146 of gawk's own tests use**
  (2026-10-31, gawk's test suite as a corpus case, docs/DONE.md): typeof, `@/regex/`
  constants, `@f()` indirect calls, namespaces, `@include`, `|&` coprocesses, patsplit,
  strtonum, mktime, strftime, `switch`, FPAT, FIELDWIDTHS, SYMTAB, FUNCTAB, PROCINFO,
  RT, ERRNO, the lint warnings, hexadecimal and octal constants in a program, `\u`
  escapes, positional `printf` arguments; nor the options `--lint`, `--posix`,
  `--re-interval`, `--traditional`, `--csv`, `-M`, `--debug`, `--pretty-print`,
  `--non-decimal-data` and `--sandbox`. A script written for Git Bash's gawk that uses
  one stops with "function `X' not defined" or a syntax error. Which are worth having
  (FPAT, FIELDWIDTHS, strtonum, strftime and mktime, `switch` and `typeof` are the ones
  scripts meet) is the user's call; each is a feature of its own.

- **No scheduled tasks** (the user, 2026-10-23): an elevated step, such as a samply or
  wpr profile, stays one the user runs by hand (`sudo pwsh -File ...`); a task with
  highest privileges that cash or Claude could start later was turned down as dangerous.
- **A CI run timed out on a TODO-only commit** (run 39966452795 on 783ec1db,
  2026-10-23): `corpus::the_ci_glue_script_matches_real_bash` (15 s) and two ConPTY
  tests (`a_program_that_breaks_the_console...`, `...took_the_mouse_gives_it_back`, 60 s)
  on slow shards 2 and 4, beside install-action's "bash startup failure" on the runner,
  while the 2.0.1 run went on at the same time. The runs before and after passed. Only
  worth looking into if it comes back.

- **Two oracle tests lost their directory part way, once** (2026-10-19, a full `it`
  run): `column_cases.sh` and `bzip2_cases.sh`, running at the same moment, found the
  directory `mktemp -d` had made for them gone ("Not a directory" for each program they
  started after, "No such file" for files they had just written); the run after passed.
  No test or corpus case was found removing temporary directories other than its own,
  and `mktemp -d` gave 40 cash processes started at once distinct names. Watch for it.

- **A benchmark of 1.10.0's compressors** (parked by the user, 2026-10-17, docs/decisions.md;
  the user asked, 2026-10-07; best of two runs,
  one tool at a time, a 19 MB tar of the sources and the 51 MB `cash.exe`, against
  Scoop's programs and WSL2's). Ahead: gzip (0.09 s against 0.4–0.5 s, 0.3 s against
  2 s), bzip2 (0.16 s against 1 s, 0.5 s against 3.3 s), zip and gzip decompressing.
  Behind, worth work: **7z compresses at half 7-Zip's speed** at the same size (again
  2026-10-11: 10.1 s against 4.4 s on a 31 MB tar, 20.5 s against 9.3 s on a 49 MB
  `cash.exe`): 7-Zip's LZMA2 runs its match finder on a thread of its own, which
  lzma-rust2 cannot, so cash is on one thread for each block of four dictionaries.
  Smaller blocks (`c=`) are as fast as 7-Zip or faster, but 2–4% larger, and the user
  wants the smaller archives (docs/DONE.md); a match-finder thread (7-Zip's `MatchFinderMt`)
  in lzma-rust2 would give both; **zstd writes files 1.5×
  zstd's size, at half its speed** (ruzstd's fastest level, 5.9 MB against 4.0 MB);
  **xz is 20% slower on one block** (6.5 s against 5.4 s; lzma-rust2's encoder) and
  decodes at two thirds of XZ Utils' speed; zip on one large member has no parallelism
  to use (2.2 s against 1.9 s).

- **A Ctrl-C or `kill` on a large `xz` waits for its blocks** (parked by the user,
  2026-10-17, docs/decisions.md; found 2026-10-16): lzma-rust2's
  threaded encoder takes the whole input at once (13 blocks of 24 MiB from a 300 MB
  file, on 16 threads) and writes the first block only when it is done, about 12 s
  later; a block cannot be stopped half way, so the stop is acted on at that first
  write (`StopToken::writer`). Nothing is lost: the archive is abandoned and the file
  kept. Acting at once would need the coding on a thread of its own, left to wind down
  writing nowhere, or a stop inside lzma-rust2's block loop. Looked into 2026-10-17:
  in lzma-rust2 0.22.0 each worker (`xz/writer_mt.rs`, `worker_thread_logic`) codes a
  whole block in one `write_all`, and `WorkPool::shutdown` joins the workers, so a drop
  waits out every block in flight. Writing the block in pieces and asking
  `shutdown_flag` between them would end it within a piece; that means taking
  lzma-rust2 (20.5k lines) in as cash's own, as crossterm was (`[patch.crates-io]`).

- **`df` with no arguments likely waits on a damaged floppy as `coolfetch` did**
  (2026-12-19, found fixing `coolfetch`'s hang, docs/DONE.md): uucore's volume list
  (`fsext/windows.rs`) walks every volume with `FindFirstVolumeW` and asks each with
  `GetVolumeInformationW` and then its size, on the one thread, with no time limit, so a
  USB floppy whose disk the driver keeps retrying should hold `df` for minutes. Not run
  against the drive: it would have held the user's new terminals again. On Linux a
  floppy is listed only once mounted; on Windows every drive letter is, so this is a
  Windows difference. `coolfetch`'s fix (`sysinfo::disk_usages`, one thread a drive,
  half a second in all) would carry over, with such a drive shown as not answering.
- **sed: upstream's newer cases that still differ from GNU sed** (2026-12-21, from the
  #28 research, rerun after the four picked fixes; the cases and both outputs are in the
  session's scratch directory, `upstreams/sed/result-after.txt`): 38 cases from 14
  uutils sed commits. The one with wrong results: `-E 's/b+?/X/'` replaces lazily, where
  GNU's ERE reads `+?` as two greedy quantifiers (dfb0564c, cab1c6ef, 12 cases). The
  rest are mistakes GNU refuses and cash runs (`s/[:alpha:]/X/`, 0be62b4e; `//Ip`,
  16965a7f), `--posix` strictness (4d438d13, 53d3df05, 6135bebc, ce791636, e95445c1),
  odd escapes (`\c\\` 606a5848, `\c` at a line end adf2b010, `\d513` dfe6d21e, a digit
  as the `s` delimiter 5b8b9246) and line numbers past 2^64 (3376f227).
- **diff: upstream added `-D NAME`/`--ifdef=NAME`** (2026-12-21, reviewing uutils
  diffutils to 6671f1b6: b7c64e2, bfced35): the merged file with `#ifdef NAME` around
  each change. cash refuses the option ("not supported by cash's diff"); its printers
  are cash's own rewrite, so it would be a printer of GNU's `ifdef.c` shape, with the
  `--line-format` family beside it, rather than a port.
- **7z: sevenz-rust2 0.25.0 to 0.29.0's fixes not picked** (2026-12-21, read for the
  #28 upstreams; only the two hang fixes of 8c99eb47b were picked and ported). To
  compare with cash's own reader, writer and extraction, the first two before the rest,
  being about safety: (1) extraction refusing an entry whose path passes a link or
  junction already in the destination (619702eda; the same commit's name rules, a drive
  prefix past the first part such as `a/C:x`, a colon, a trailing dot or space, a device
  name, cash's `7z x` already has as 7-Zip's `Correct_PathPart`: `_` for each, checked
  2026-12-21 in `sevenzip/extract.rs`); (2) the
  memory limit covering the header's parsed counts of entries, blocks and sub-streams
  (d181468ae); then the writer storing an encoded header's CRC in its block (9aff1a303,
  cash's reader already checks it), a failed push restoring the writer's position
  (576e3f178), and an entry whose data ends before its size or a sub-stream given to an
  entry without a stream (8ce11e12f, f222e6d19, 0.25.0). Upstream's new API (limits,
  progress, cancellation, block layout) is not cash's.
- **reedline: fixes up to 0.54.0 not picked, to check against cash** (2026-12-21, read
  for the #28 upstreams; #1338, #1236, #1264 and #1280 were ported). #1377, clearing the
  console's virtual terminal input flag a program left set, cash already does before
  every prompt (`repair_before_prompt` in `cash-win32/src/console.rs`, checked
  2026-12-21). Left: the painting fixes (#1241 control characters
  shown rather than sent, #1295 a wrapped hint clipped to the screen, #1304 and #1320
  flicker and repaint), #1263 Ctrl-J as a line ending in a pasted batch, and the menu
  fixes (#1261, #1303, #1331, #1359).
- **Alt-U, Alt-L and Alt-C act on the whole word; readline acts from the cursor**
  (2026-12-21, porting reedline #1280): Bash's `upcase-word`, `downcase-word` and
  `capitalize-word` change the case from the cursor to the end of the word (or of the
  next one, from a blank), so `hELLO` with the cursor on `E` gives `hEllo` under Alt-C
  where cash gives `Hello`, and Alt-C at the end of a word changes the next word.
- **Bundled `cut` and `od` write an error ahead of output they made before it**
  (2026-12-21): `cut -c1-3 big nosuch big 2>&1` puts the error at line 198684 of
  200001, `od -c` at 80385; GNU flushes its output before each error. Both hold their
  output in a buffer of their own and flush it at the end; `head`, `tail`, `nl` and
  `tac` are in order. Seen only with `2>&1`.
---

## Decided, written down so it is not decided twice

In [docs/decisions.md](docs/decisions.md), by topic (moved 2026-10-11); new decisions go there.
