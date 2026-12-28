# rune-media-av, with two repairs

The crate `crates/rune-media-av` of [Rune](https://github.com/anomalyco/rune) (MIT, see `LICENSE`)
at revision `45b360cafadc85dfea7727e9eb6ed7bcc23b887c`, the one `native/Cargo.toml` pins.
`[patch]` there puts it in place of the crate from git.

**Delete this folder and the `[patch]` when Rune has the repairs.** When the pinned revision
moves, copy the crate again.

## What differs

Our lines are marked with `talia:`.

- `src/video/macos/` (`asset.rs`, `playback.rs`, `port/player.rs`, `port/status.rs`): a video from an
  address starts at once, at the first play and after a jump. Rune let `AVPlayer` first gather what it
  thought it needs. One that ran empty goes on when a second of it is there again, and a jump may take
  30 seconds, not two, before it is started all the same. Files and sounds are as in Rune.
- `src/video/linux/pipeline.rs`: a video that is played from an address has GStreamer's
  `ring-buffer-max-size` (2 MiB), so a small one is not read to its end before the first picture. It is
  played by `playbin`, which Rune takes on known graphics cards only: `playbin3` sometimes stands still
  for seconds with that buffer. Files, sounds and still pictures are as in Rune.
- `Cargo.toml`: each `workspace = true` is written out, siblings as git dependencies of the
  same revision, and the tests and dev-dependencies are gone.
- The files that only hold tests are gone.
- `Cargo.toml` also allows all warnings, as cargo does for a crate from git.
- `rustfmt.toml` keeps `cargo fmt --all` off Rune's code.
