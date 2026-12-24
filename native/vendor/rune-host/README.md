# rune-host, with one repair

The crate `crates/rune-host` of [Rune](https://github.com/anomalyco/rune) (MIT, see `LICENSE`)
at revision `45b360cafadc85dfea7727e9eb6ed7bcc23b887c`, the one `native/Cargo.toml` pins.
`[patch]` there puts it in place of the crate from git.

**Delete this folder and the `[patch]` when Rune has the repair.** When the pinned revision
moves, copy the crate again.

## What differs

- One condition in `src/window/host/any_host/turn.rs` (`about_to_wait_in_turn`): a covered or
  minimised window is not asked to redraw because the fonts changed. A covered window never
  lays out, so `follow_font_families` stays true from the moment a late fallback font (emoji,
  CJK) arrives, and each redraw asked for led to the next: a whole core, until the window
  showed again. Uncovering a window asks for a redraw of its own, which draws the late font.
- `Cargo.toml`: each `workspace = true` is written out, siblings as git dependencies of the
  same revision, and the dev-dependencies are gone.
- The files that only hold tests are gone.
- `Cargo.toml` also allows all warnings, as cargo does for a crate from git.
- `rustfmt.toml` keeps `cargo fmt --all` off Rune's code.
