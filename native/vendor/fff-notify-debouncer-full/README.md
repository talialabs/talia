# fff-notify-debouncer-full, for the notify that talia uses

The crate [fff-notify-debouncer-full](https://crates.io/crates/fff-notify-debouncer-full) 0.9.4 (MIT or
Apache-2.0, see `LICENSE-MIT` and `LICENSE-APACHE`), as crates.io has it. `[patch.crates-io]` in the
`Cargo.toml` of the server's workspace puts it in place of that one. `fff-search` 0.11.0, the engine of the
file search, asks for it, and the published one does not compile with a `notify` later than `9.0.0-rc.4`,
which can hang for good on a Mac when a folder is watched or left.

**Delete this folder and the `[patch]` when `fff-search` moves to 0.12.1 or later**, which uses
`notify-debouncer-full` as it is. It has to be the version upstream's file search has.

## What differs

- `src/lib.rs`: `watched_paths` makes its pairs of the `WatchedPath`s that notify gives since 9.0.0-rc.9.
- `src/lib.rs`: `update_paths` ends with an error at an operation it does not know, as `PathOp` may get more.
- `Cargo.toml` asks for notify 9.0.1, and allows all warnings, as cargo does for a crate from the
  registry; `rustfmt.toml` keeps `cargo fmt --all` off this code.
- The tests and what only they need are gone.
