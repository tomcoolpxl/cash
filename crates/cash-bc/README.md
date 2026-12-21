# cash-bc

POSIX `bc` for Cash, absorbed and adapted from [posixutils-rs](https://github.com/rustcoreutils/posixutils-rs).

- **Original source:** `posixutils-calc` 0.9.0 (`calc/bc.rs` and `calc/bc_util`)
- **Imported revision:** `96bd8a372541cf7e4c427010a5414a40cf20c805`
- **Revision date:** 2026-09-25
- **License:** MIT (see LICENSE)

`src/bc_util` is upstream's, with the two changes listed below (4 and 7); `src/lib.rs`
replaces upstream's `bc.rs` binary, and `tests/cases` is upstream's suite, which cash
runs from `crates/cash/tests/bc.rs`.

## Adaptations for Cash

1. **Library entry point:** `pub fn run_bc(args) -> i32` for Cash's bundled-command
   dispatcher (`cash --invoke-bundled bc`), returning the exit status instead of calling
   `std::process::exit`. The interpreter still runs on a large-stack thread, so its own
   recursion limit, not a guard page, stops a runaway program.
2. **No gettext, `plib` or rustyline:** messages are English literals; `src/diag.rs`
   reproduces the part of `plib::diag` bc uses, with the same output format; standard
   input is read a line at a time without prompts, as POSIX bc reads it.
3. **CRLF input (Cash D20):** a CRLF line is read as an LF line, from a file or standard
   input; a lone CR is still an illegal character.
4. **No leading zero:** a value below one prints as `.33`, `-.5`, as GNU, BSD and
   BusyBox bc print it; upstream printed `0.33`. This is the change in
   `bc_util/number.rs`, and the expected output in upstream's unit tests,
   `tests/cases/*.out` and three tests in `tests/cases/mod.rs` changed with it.
5. **GNU options accepted:** `-q`/`--quiet`, `-s`/`--standard` and `-w`/`--warn` change
   nothing (there is no banner, and this bc is always POSIX bc); `--mathlib` is `-l`;
   `-i`/`--interactive` recovers from errors as a terminal session does.
6. **GNU extensions named:** POSIX bc only, by decision, but for comparisons (9). When input fails to parse,
   `src/gnu.rs` names the first GNU-only construct in it — `print`, `read()`, `else`,
   `&&`, `||`, `!`, `#` comments, `last`, `halt`, `continue`, `limits`, multi-letter
   names — so a GNU script fails with a reason rather than only "expected a newline".
7. **One-line functions:** a function body may start on the line of its `{`
   (`define f(x) { return (x); }`), as in GNU, BSD and BusyBox bc; POSIX requires a
   newline there. Upstream took the same in `22587a83`, and since 2026-12-21 the parser
   is upstream's.
8. **Tests:** `tests/cases/mod.rs` reaches its helpers through `crate::plib`, which
   `crates/cash/tests/it/bc.rs` provides by running `bc` inside cash. Where cash prints
   a fraction without its leading zero (4), the expected output says so.
9. **Comparisons are expressions (2026-10-17, the user's choice):** upstream's change of
   0.9.1 (`5acc57e0`), taken whole: `<`, `>`, `<=`, `>=`, `==` and `!=` may stand in any
   expression, valued 1 or 0, binding looser than assignment and associating left, as
   in GNU bc, so `echo "1.5 > 1.2" | bc` prints 1 where it was a syntax error. Conditions
   are ordinary expressions, true when not 0. `tests/cases/relational_expressions` is
   upstream's, its expected output GNU bc 1.07.1's. posixutils-rs' other commits to
   0.9.1 build and test on Windows or word a write to a full device, which cash's bc
   does not meet; `upstreams.toml` says reviewed to it.
10. **Fixes of 2026-12-21 (the user's pick):** upstream's `-l` accuracy of `e()` and the
   stall of `a()` on a large argument (`8e2dfc29`), `quit` inside a loop or `if`
   (`8dd884df`) and after a runtime error (`50598e4e`), a compound assignment's target
   evaluated once (`2e826dda`) and before the value (`f71c2024`), `1^10000000`
   (`2d0013cc`), a bare `.`, repeated function variables and `-l -l` (`6e9f62d9`), and
   GNU bc's newline before a body or `{` and `return x` (`22587a83`), with their tests.
   Repeated options are accepted for every option, not only `-l`; a bare `.` before a
   line continuation waits for the next line, as cash reads one line at a time.
