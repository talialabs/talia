# blitz-paint, with what agents' pages need of it

The crate `packages/blitz-paint` of [Blitz](https://github.com/DioxusLabs/blitz) at revision
`5a130bcb418d6d51215196f982bf7b26a73d4512`. Everything `../blitz-dom/README.md` says of its licence,
its `[patch]` and its `Cargo.toml` holds here as well.

## What differs

- The borders of tables in the collapsing model, each line drawn once.
- The background, border and shadow of inline elements, also over several lines
  (`render/inline_box.rs`), their opacity, and ellipses.
- Gradients: stops as "color stop fixup" says, colours blended as CSS says, one that repeats is
  drawn as the few that are different, and round ones scale with the screen. SVG pictures behind an
  element repeat.
- Blur and shadows scale with the screen, a shadow's blur is half its number, and no edge of them
  is cut off. Effects take in what overflows the element.
- Check boxes, radio buttons, sliders, buttons and fields as Chromium draws them, in the page's
  `accent-color`, and the triangle of a `<summary>`.
- A picture that is missing has a frame, and none that is stretched shows its right edge at its
  left one.
- Letters are drawn as the font has them, on whole rows of pixels, without hinting.
- `clip-path: circle(…%)` is a share of the diagonal, and an `<svg>` without a `viewBox` keeps its
  size.
