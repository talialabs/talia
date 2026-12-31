# rune-host, with five repairs

The crate `crates/rune-host` of [Rune](https://github.com/anomalyco/rune) (MIT, see `LICENSE`)
at revision `45b360cafadc85dfea7727e9eb6ed7bcc23b887c`, the one `native/Cargo.toml` pins.
`[patch]` there puts it in place of the crate from git.

**Delete this folder and the `[patch]` when Rune has all five.** When the pinned revision
moves, copy the crate again.

## What differs

- One condition in `src/window/host/any_host/turn.rs` (`about_to_wait_in_turn`): a covered or
  minimised window is not asked to redraw because the fonts changed. A covered window never
  lays out, so `follow_font_families` stays true from the moment a late fallback font (emoji,
  CJK) arrives, and each redraw asked for led to the next: a whole core, until the window
  showed again. Uncovering a window asks for a redraw of its own, which draws the late font.
- `src/platform/xauthority.rs` (new, and its line in `src/platform.rs`), which the app's `main`
  calls before it starts a thread: on Linux it names the X authority file in the environment, so that two threads that
  connect to X at once do not corrupt the heap in libXau. Rune has the repair when its event loop
  and its GPU prewarm no longer connect at the same time, or when it does this itself; the call in
  `crates/app/src/main.rs` and the app's `rune-host` dependency go then too. It is talia's own code and has one `unsafe` block,
  `set_var`, which the app's crates may not have: it runs only while the process has one thread.
- `src/render/warm_film.rs` (new, talia's own code), called in `start_gpu` (`src/window/linux/handover.rs`): a window that
  the processor draws goes to Mesa's software GPU only when that has compiled what the window needs, a picture, a
  film and rows of text too, on a device of their own beside the window's (`Gpu::device_on` is open to the crate for it),
  which is waited for 20 seconds at most. Rune reported it ready as soon as its test frame was handed in. Mesa compiles while it draws and holds the
  whole device, so the window stood still, for two to three seconds the first time ever.
- `src/input/even_scroll.rs` (new, talia's own code) and what uses it, each behind `target_os = "macos"`:
  what macOS reports after the fingers have left the trackpad (`gliding` in `src/input/time.rs`) waits in a
  queue on screens of 60 or 120 Hz, and each frame takes what belongs to its own time (`on_wheel` and
  `release_scroll` in `src/window/host/events/window/pointer/gestures.rs`, called from `gate` in
  `src/window/host/draw/frame.rs`). While the queue holds something, frames keep coming
  (`settle_pace.rs`, `any_host.rs`, `events/paint.rs`), and any other input takes all of it first
  (`events/window/mod.rs`). During a glide no tick is left out to drain the queue of drawables
  (`keep_frame` in `src/platform/display_link/mod.rs`, called from `gate`). Rune draws whatever has come by the time a frame is drawn, and since the
  reports are not in step with the screen, an even glide moved by nothing in one frame and twice as much in
  the next. Rune has the repair when it samples the trackpad at the frame's time.
- `next_frame_at` in `src/window/cpu_first.rs`, used by `backoff_to_refresh` in `cpu_first/frame_host.rs` (called from
  `linux/cpu_frame.rs` and `macos.rs`, which now give it the time the frame began): where the processor draws the
  window and no compositor says when the next frame is due (X11 without a graphics chip), the wait of one screen
  interval began when a frame was done. With 8 ms of work that made 25 ms from frame to frame, 40 a second instead
  of 60. It now begins with the frame.
- `Cargo.toml`: each `workspace = true` is written out, siblings as git dependencies of the
  same revision, and the dev-dependencies are gone.
- The files that only hold tests are gone.
- `Cargo.toml` also allows all warnings, as cargo does for a crate from git.
- `rustfmt.toml` keeps `cargo fmt --all` off Rune's code.
