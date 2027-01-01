# rune-kit-core, with twelve repairs

The crate `crates/rune-kit-core` of [Rune](https://github.com/anomalyco/rune) (MIT, see `LICENSE`)
at revision `45b360cafadc85dfea7727e9eb6ed7bcc23b887c`, the one `native/Cargo.toml` pins.
`[patch]` there puts it in place of the crate from git.

**Delete this folder and the `[patch]` when Rune has the repairs.** When the pinned revision
moves, copy the crate again.

## What differs

- `src/diff/view/rows.rs`: with lines wrapped, a run of letters wider than its column goes on in
  the next row instead of being cut off.
- `src/diff/view/rows.rs` and `view.rs`: the stacked view has one column of line numbers, a
  removed line's old one and else the new one, as Pierre draws it. `chrome.rs`: the column is as
  wide as the two buttons that open lines.
- `src/diff/view/rows.rs`: in the stacked view, marked text takes the removed and the added lines it
  goes over. Rune left out those of one side, neither marked nor copied. Side by side it still
  keeps to the side it began on.
- `src/diff/`: `DiffState::set_unknown_rest` shows a row after the last hunk of a changed file
  whose whole text is unknown, "More unchanged context may be available"; it can be pressed.
  `DiffState::gap_folds` and `set_gap_folds` keep what was opened over a `set_files`.
- `src/diff/state/`: `DiffState::selected_text` gives every line that is shown as selected, also the
  removed ones of a selection that starts on the new side, and Ctrl+C leaves marked words to the
  runtime instead of copying the selected lines.
- `src/diff/view.rs`: `DiffView::handlers_version` builds the rows again when what their handlers
  have captured is another one. Rune kept a row with its old handlers, so a press in a diff whose
  tab had moved was for the pane it came from.
- `src/diff/view/chrome.rs` and `line_info.rs`: the buttons that open lines tell the pointer their
  name, as every button of the app that is only a sign. Rune gives it to screen readers only.
- `src/code_editor/`: `CodeEditor::line_room` leaves room under a line for an element. Rune has
  that for a text field (`El::line_widget`), but the editor's line numbers did not move with it.
  With one, a read-only editor does not say so to what stands in its rooms: a field there takes
  words. `line_button` shows an element at a line's number, and `on_line_hover` says which line the
  pointer is over.
- `src/markdown/parser/math.rs`: `\[1\]` and `\[1, 2\]` in a line are words, as in the web app: a
  citation's number and not a formula.
- `src/overlays/select.rs`: an open list begins at its current option and shows it, as Base UI's
  does, also when the pointer opened it. In Rune's the first arrow only showed the option.
- `src/overlays/select.rs`: `Select::explains` draws the second text of each option under its name.
  In Rune's only who hears the screen is told it.
- `src/overlays/popover.rs` and `menu/item/render.rs`: a submenu with too little room on both sides
  of its row opens below it, or above, at its full width, as Base UI's does. Rune squeezed it into
  the wider side and cut its words.
- `src/tokens/metrics/overlays.rs`, `src/overlays/menu/mod.rs` and `menu/item/render.rs`: `MenuMetrics`
  has `radius`, `shadow`, `row_padding`, `separator_inset` and `icon` too, each `None` for what Rune draws. In
  Rune's the corner is that of every button, and the rest is fixed.
- `Cargo.toml`: each `workspace = true` is written out, siblings as git dependencies of the
  same revision, and the dev-dependencies are gone.
- The files that only hold tests are gone.
- `Cargo.toml` also allows all warnings, as cargo does for a crate from git.
- `rustfmt.toml` keeps `cargo fmt --all` off Rune's code.
