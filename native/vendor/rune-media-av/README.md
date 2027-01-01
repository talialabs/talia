# rune-media-av, with two repairs

The crate `crates/rune-media-av` of [Rune](https://github.com/anomalyco/rune) (MIT, see `LICENSE`)
at revision `45b360cafadc85dfea7727e9eb6ed7bcc23b887c`, the one `native/Cargo.toml` pins.
`[patch]` there puts it in place of the crate from git.

**Delete this folder and the `[patch]` when Rune has the repair.** When the pinned revision
moves, copy the crate again.

## What differs

Our lines are marked with `talia:`.

- `src/video/macos/` (`asset.rs`, `mod.rs`, `playback.rs`, `port.rs`, `port/`): a video from an
  address starts at once, at the first play and after a jump. Rune let `AVPlayer` first gather what it
  thought it needs. One that ran empty goes on when a second of it is there again; when nothing more
  comes for ten seconds, it seeks to where it stands, which asks the server again. One whose clock
  runs on where nothing is loaded goes back to its last picture. A jump may take 30 seconds, not two,
  and one that failed is started when a second is there. Files and sounds are as in Rune. Picture in
  picture, which the app does not have, would take a video that ran empty for one that a person
  paused (`pip_state.rs`).
- `src/video/linux/still.rs`: `first_picture` reads a video's first picture without a player, and
  `has_players` lets GStreamer make its list of plugins, and `gets_ready` loads what `first_picture`
  needs, by the file's ending (`load_decoder` in `ffi.rs`), while the file is on its way. The picture has the colours the player shows
  (`shown_by_player`, `caps.rs`), and is no larger than it is shown. One with too many pixels (`ffi.rs` reads them from
  the list of streams) or with HDR or wide colours is refused. `src/video/linux/ffi/element.rs`: what is read here and
  there from a `MediaStream` gets exactly as many bytes as it asked for. It got 4096 at least, and
  the decoder refused every smaller picture.
- `Cargo.toml`: each `workspace = true` is written out, siblings as git dependencies of the
  same revision, and the tests and dev-dependencies are gone.
- The files that only hold tests are gone.
- `Cargo.toml` also allows all warnings, as cargo does for a crate from git.
- `rustfmt.toml` keeps `cargo fmt --all` off Rune's code.
