# rune-kit-core, with four repairs

The crate `crates/rune-kit-core` of [Rune](https://github.com/anomalyco/rune) (MIT, see `LICENSE`)
at revision `45b360cafadc85dfea7727e9eb6ed7bcc23b887c`, the one `native/Cargo.toml` pins.
`[patch]` there puts it in place of the crate from git.

**Delete this folder and the `[patch]` when Rune has the repairs.** When the pinned revision
moves, copy the crate again.

## What differs

- `Cargo.toml`: each `workspace = true` is written out, siblings as git dependencies of the
  same revision, and the dev-dependencies are gone.
- The files that only hold tests are gone.
- `Cargo.toml` also allows all warnings, as cargo does for a crate from git.
- `rustfmt.toml` keeps `cargo fmt --all` off Rune's code.
