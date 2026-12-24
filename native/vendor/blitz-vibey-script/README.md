# blitz-vibey-script, with a way for the app to answer scripts

The crate `packages/blitz-vibey-script` of [Blitz](https://github.com/DioxusLabs/blitz) at revision
`5a130bcb418d6d51215196f982bf7b26a73d4512`. Everything `../blitz-dom/README.md` says of its licence,
its `[patch]` and its `Cargo.toml` holds here as well.

## What differs

- `ScriptHost` (`host.rs`): the global function `__blitz_host(name, …)` asks the crate around this
  one. `crates/page` draws the page's `<canvas>` elements with it.
- `value` of a slider is the slider's, not its attribute.
- A script beside a page that is at no place (`<script src="js/a.js">`) is left out, as in a
  browser that can't find it.
