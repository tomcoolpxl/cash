# cash-reedline

The line editor of cash's prompt: [reedline](https://github.com/nushell/reedline) 0.51.0,
© 2021 the Nushell Project Developers, under the MIT License (`LICENSE`), made cash's own
on 2026-10-10, with 0.52.0's fixes ported on 2026-10-17. From 2026-09-26 until then it
was carried in `vendor/reedline` as a patched copy. The package is `cash-reedline`; its
library keeps the name `reedline`, so cash's code, its tests and the examples in its
documentation say `reedline::`.

## Made cash's own (2026-10-10)

- **Features cash never turned on are gone**, with their code and dependencies: the
  system clipboard (`arboard`), `bashisms`, the SQLite history (`rusqlite`), the external
  printer (`crossbeam`), the idle callback and `libc`. Helix mode, on by default and so
  compiled into cash though cash never offered it, went on 2026-10-11: its machine and
  key bindings, its prompt modes, `HelixChangeMode`, the resting policy over the line
  end, and the four editing commands only its keys emitted (`SelectLine`,
  `EraseSelection`, `PasteAtSelectionEdge`, `LineStartNonBlank`). The selection model
  Helix gave the core editor stays: vi and emacs run on it.
- **What could panic in the code cash runs** now returns an error or says why it cannot:
  - a history that cannot be read or written is an error from `print_history` and the
    history search, where it was `expect("todo: error handling")`; moving through it
    leaves the line as it is, and a hint is not shown; a line it will not store is
    still returned (0.52's way, below);
  - a substring search through the history shows the line found, or what was typed, as
    the prefix search does: reedline left that case to `todo!()`, a crash if reached;
  - `Menu::settings` has no default that panics: every menu says (cash's `QuoteAwareMenu`
    passes its wrapped menu's on);
  - the undo stack shortened itself with `truncate` rather than a `resize_with` whose
    closure panicked; since 0.52 it has no index to go wrong (below);
  - where the editor cuts its text at positions it keeps on character boundaries, each
    module says why they are (every caret goes through `rest_policy::recohere`).
- **Six types its public items use are exported** (`KeyCombination`, `RepaintSignal`,
  `EditType`, `EventStatus`, `MenuSettings`, `PainterSuspendedState`), as the workspace's
  `unnameable_types` asks, with documentation.
- **Lints and edition.** The workspace's lints apply; the style ones reedline was not
  written to are allowed in `src/lib.rs`, as for `cash-sed`. The edition is the
  workspace's, 2024 (2026-10-11): one returned iterator keeps 2021's captures
  (`+ use<>`), one pattern derefs before its `ref` bindings, and the code is in the 2024
  style.
- A test of crossterm's colour codes asks for colour, so `NO_COLOR` in a developer's
  shell no longer fails it.

## reedline 0.52.0's fixes (2026-10-17)

Ported one by one against this copy, each with upstream's tests and marked
`reedline 0.52` where the code says why:

- **Panics closed**: a vi count past `u16::MAX` saturates; an empty `UntilFound`
  binding is accepted; the menus' selection parsing and `truncate_with_ansi` cut where
  they should (the cut could land in one segment at an offset found in another); the
  list menu's page, the columnar and IDE menus' display widths and the description
  menu's example are read through `get`; the columnar menu's grid is `NonZero` in both
  directions, so moving over a menu still waiting for its answer, `with_columns(0)` or
  a terminal 0 columns wide no longer divides by zero, and neither do the description
  menu and the cursor column; a highlighter's style range inside a multi-byte character
  styles the whole grapheme; the undo stack is a zipper of undo, current and redo, with
  no index to go stale.
- **Behaviour fixed**: vi `P` of a whole line puts it above the current line, not above
  the one before; the menus' `string_difference` keeps the whole diff when the old text
  is a start of the new; moving between the lines of a recalled multi-line entry keeps
  the history walk going; Enter over an open menu with no suggestions submits the line;
  a line the history refuses to store is still returned, kept like an excluded one, with
  the error left for `take_history_save_error`; a terminal that does not answer the
  cursor query in time no longer fails `read_line` (upstream's report was brush exiting
  the shell); the right prompt survives the erase on exit; the cursor row, the rows
  reserved and a click are all worked out by one grapheme walk, so a double-width
  character at the margin no longer puts the cursor a row out; a resize records the
  cursor row as such (`PromptStartRow::Resized`) instead of beside a flag.

Not taken:

- *No-op cursor moves fall through* and *Up and Down report whether they moved*: they
  build on an edit status cash's copy does not carry, and cash binds no chain where a
  move is followed by anything (Reedline's emacs bindings put the move last).
- *Re-use a bottom-row prompt if the cursor returns unmoved*: patch 1 below already
  re-uses a prompt only when the cursor is back on the very cell.
- *Trust the measured cursor row over a short terminal size*: it answers a stale kernel
  window size on Unix; on Windows the size and the cursor both come from the console.
- *Propagate history errors*: a history that fails while moving through it leaves the
  line as it is here, rather than ending `read_line`.
- The features, the SQLite, Helix and external printer fixes, and refactors that only
  reshape code (paste-after's shape, the prompt height's `- 1`).

## Three fixes up to reedline 0.54.0 (2026-12-21)

Picked by the user from the fixes after 0.52.1, each with upstream's tests:

- **A buffer taller than the screen**: an empty prompt indicator, cash's, counts the
  row it shares with the prompt's last line, so the view no longer starts a row early
  and scrolls one row up on every key (#1338); the count saturates where a terminal of
  no rows or one made it 0 - 1 (#1236).
- **Shift with a key that is not a character** falls back to the key's binding without
  Shift where it has none of its own: Shift+Backspace deleted nothing while typing
  capitals (#1264). Shift+Enter keeps its own binding, a new line.
- **Alt-C capitalizes the word** under the cursor, the first letter upper case and the
  rest lower, and moves past it, as Alt-U and Alt-L treat the whole word (#1280); it
  changed one letter. `bind`'s `capitalize-word` is this command now. readline changes
  the case from the cursor forward instead (TODO.md).

## The changes made while it was a patched copy

The tests and comments elsewhere in cash refer to these by number.

1. **A host command's output is not painted over** (`src/painting/painter.rs`,
   ROADMAP item 15). After a `bind -x` command (`ExecuteHostCommand`), Reedline redrew
   the prompt on its old rows whenever the cursor came back anywhere inside them, and
   that range runs one row past a single-line prompt. A command that printed one line
   ended there, so `bind -x '"\C-t": echo hi'` showed nothing: the prompt was redrawn
   over `hi`. The painter now records the cursor's cell when it suspends and redraws in
   place only when the cursor is back on exactly that cell; otherwise the prompt goes
   where the cursor is. That also covers upstream's flush-at-bottom case
   (nushell/reedline#1130). Upstream's main branch records the same cell but still
   uses the range above the bottom row, so the bug is there too.

   Cash's side (`crates/cash-interactive/src/reedline/input_backend.rs`) clears the
   line before running the command, as Bash does, so the output starts where the
   prompt was and the prompt returns below it, byte for byte as in Bash 5.3.

2. **A keystroke no longer redraws the prompt** (`src/painting/painter.rs`,
   `src/painting/utils.rs`). Reedline cleared from the prompt's first row and printed
   the prompt and the line again on every key. With Starship that is a colored status
   line, glyphs included, for each character typed or deleted: 178 bytes per Backspace
   through ConPTY where PowerShell sends 68, all of it for the terminal to parse and draw
   again. The painter now records the prompt it drew (text, colors, row, screen size);
   a paint that would draw the same one, with nothing written, scrolled or re-anchored
   in between, moves to where the input starts and redraws from there. A right prompt,
   a large buffer, a prompt ending on the margin, a resize, a scroll, a new line or
   anything that invalidates the anchor still gets the full paint.

   Such a paint erases only the rest of the input's row when neither it nor the paint
   before drew anything below that row (no wrap, no menu, no multi-line input or hint).
   ConPTY resends every row an erase covers, blank or not, so erasing to the end of the
   screen made a prompt at the top of an empty screen cost the whole screen on each key.

3. **A paste is not held back for 100 ms** (`src/engine.rs`). After a burst of more than
   ten events Reedline waits `POLL_WAIT` for more before painting, and every paste ended
   with that wait running out. It is 10 ms now: a paste reaches the console in one piece,
   and one that stalls longer is painted in two batches, which costs a repaint.

4. **An abbreviation expands however the keys were read** (`src/engine.rs`, spec D60).
   Reedline merges the keys of one read into one edit and tried abbreviation expansion
   only when that edit began with a space. Keys that arrive faster than the prompt
   repaints are read together, so `gco` then Space became one edit starting with `o`, and
   `gco` stayed as typed. The edit now runs up to each space it inserts, tries expansion
   there, and goes on. A bracketed paste arrives as one inserted string rather than as
   spaces, so pasted text still never expands, as in fish.

5. **Keys typed after a bound key are kept** (`src/engine.rs`). A key bound to a host
   command (`bind -x`, and cash's own Ctrl-X Ctrl-E and Alt-arrows) ends the read, and
   Reedline dropped the rest of the batch it arrived in: typing on straight after Ctrl-R
   for atuin, or after Ctrl-T for fzf, lost those keys. The rest of the batch is now kept,
   unparsed, and read first by the next read, so it meets the bindings the command may
   have changed. Keys typed after Enter never reach this batch: the console is read only
   up to an Enter (crossterm's patch).

6. **Tab over a history hint opens the menu on the hint's value** (`src/engine.rs`,
   `src/menu/mod.rs`, `src/menu/columnar_menu.rs`, `src/menu/menu_functions.rs`; spec
   D40). The hint and the completion menu knew nothing of each other. With
   `cd docker-labs/` in history, `cd dock` showed the hint `er-labs/`, and Tab opened
   the menu on its first value, `docker-fullstack-lab/`.
   - As a menu opens, the engine offers it the line the hint would make, through a new
     `Menu::set_hinted_line` that other menus ignore. It asks the hinter again for the
     line on screen, because keys read in one batch leave the last paint's hint behind.
     This happens only where a hint could be accepted: hints active, the cursor at the
     buffer end.
   - On its first final answer, the columnar menu selects the value whose acceptance
     turns the buffer into the longest start of that line
     (`CompletionDisplay::index_leading_to`). A value that appends a space counts only
     where the line has whitespace after it, or ends.
   - A move or an edit in the menu drops the line.
   - Cash's menu wrapper (`QuoteAwareMenu`) forwards the call.

7. **A Tab that inserts the shared prefix does only that** (`src/engine.rs`, spec D40).
   With partial completions on, Reedline spliced in the prefix the suggestions share and
   opened the menu beneath it, on the same Tab. With the new
   `with_shared_prefix_first(true)`, which cash sets, the menu is closed again, and the
   next Tab opens it, as Bash lists only on a later Tab.
   - A Tab with nothing shared left to insert opens the menu at once.
   - `decide_menu_completion` now returns what the caller does next (`MenuOpening`), so
     the `Menu` event and a late answer in `settle_completions` still decide alike.
   - Off by default, so Reedline's own behaviour and tests stay as they were.

8. **Text typed ahead of an Esc keeps its order in vi mode** (`src/engine.rs`,
   2026-10-05). `process_input_batch` parsed a whole batch of keys, then ran the events
   under the mode the parsing ended in. Text and an Esc read together (fast typing, a
   paste, a slow link) were inserted under vi normal mode, whose cursor rests on a
   character, so each insert after the first landed before it: `abc` Esc became `bca`.
   Each event now carries the mode it was parsed under, the editor takes that mode
   before running it, and a run of fused edits is cut where the mode changes;
   `run_edit_commands` keeps re-syncing to the current mode when a host calls it.
   Test: `engine::tests::text_and_esc_in_one_batch_insert_in_order`.

9. **Accepting the next line can be set on a `Reedline` in use** (`src/engine.rs`,
   2026-10-05). `with_immediately_accept` is a builder, which takes the `Reedline` by
   value; cash's croot picker (spec D73) sets a line like `cd src/` and has it accepted
   by the next `read_line`, which paints it first, on the `Reedline` the input backend
   holds. `set_immediately_accept` does that by reference.

10. **A host command can take the keys typed after its key** (`src/engine.rs`,
    2026-10-10). Patch 5 keeps the keys read together with a host command's key for the
    next read; but cash's pickers (Ctrl-R's history, spec D79; Alt-E's, D73) are that
    host command, and keys typed straight after Ctrl-R belong to their filter, not to
    the line after the picker closes. `take_pending_input` hands them to the host
    command, and `give_back_input` returns what it did not use to the next read.
    Test: `engine::tests::a_host_command_takes_the_keys_after_it_and_gives_back_the_rest`.
