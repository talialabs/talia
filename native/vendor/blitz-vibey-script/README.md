# blitz-vibey-script, with a way for the app to answer scripts

The crate `packages/blitz-vibey-script` of [Blitz](https://github.com/DioxusLabs/blitz) at revision
`5a130bcb418d6d51215196f982bf7b26a73d4512`. Everything `../blitz-dom/README.md` says of its licence,
its `[patch]` and its `Cargo.toml` holds here as well.

## What differs

- `ScriptHost` (`host.rs`): the global function `__blitz_host(name, …)` asks the crate around this
  one. `crates/page` draws the page's `<canvas>` elements with it.
- Events (`runtime/events.rs`, `dom/event.rs`): heard from the window down and up again, with
  `eventPhase`, by an element's `onclick` after its listeners. They are instances of `PointerEvent`,
  `KeyboardEvent` and so on, which inherit from each other as in a browser, and have `movementX`,
  `offsetX`, `which`, `relatedTarget` and `view`.
- `document.activeElement` is the body when nothing has the focus.
- `value` of a slider is the slider's, not its attribute.
- A script beside a page that is at no place (`<script src="js/a.js">`) is left out, as in a
  browser that can't find it.
- `ScriptDocument::take_console` (`runtime.rs`, `state.rs`): the first messages a page wrote to its
  console, each cut short, with its uncaught errors in between.
