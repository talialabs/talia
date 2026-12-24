# parley_web, with room for the edges of inline elements

The crate `packages/parley_web` of [Blitz](https://github.com/DioxusLabs/blitz) at revision
`5a130bcb418d6d51215196f982bf7b26a73d4512`. Everything `../blitz-dom/README.md` says of its licence,
its `[patch]` and its `Cargo.toml` holds here as well.

## What differs

- `InlineBuilder::push_edge`: the margin, border and padding before or after an inline element's
  words, which is no part of the text. White space collapses through it, and no line breaks between
  it and the word.
- Lines break where Chromium breaks them.
- A tab in text that keeps its white space reaches the next of the stops eight letters apart.
