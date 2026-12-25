# blitz-dom, with what agents' pages need of it

The crate `packages/blitz-dom` of [Blitz](https://github.com/DioxusLabs/blitz) (MIT or Apache-2.0,
see `LICENSE-MIT` and `LICENSE-APACHE`) at revision `5a130bcb418d6d51215196f982bf7b26a73d4512`, the
one `native/Cargo.toml` pins. `[patch]` there puts it in place of the crate from git, together with
`blitz-paint`, `blitz-vibey-script` and `parley_web` beside it: they belong together.

**Delete the four folders and their `[patch]` when Blitz draws what is listed here.** When the
pinned revision moves, copy the crates again and put these changes on them;
`diff -r <Blitz>/packages/blitz-dom/src src` shows them.

## What differs

Each was a difference between a page as Chromium draws it and as Blitz did, found by laying a few
hundred pages of agents next to each other.

- Tables: collapsed borders (`layout/collapsed_borders.rs`), columns as wide as their words ask for
  (`layout/table_columns.rs`), captions.
- Inline elements have their box: margin, border and padding take room in the line, and
  blitz-paint gets where they begin and end. A line does not break between an edge and its word.
- `text-overflow: ellipsis` (`layout/inline/cut.rs`).
- SVG inside a page: attributes and elements keep their names' capitals (`node/svg_names.rs`), CSS
  rules reach it (`node/svg_style.rs`), `x`, `width`, `r` and the like may be CSS
  (`node/svg_geometry.rs`), and `dominant-baseline` may be an attribute.
- Pictures and drawings keep their ratio when only one side is limited.
- `innerHTML` is written as HTML is read: no `<i/>`, and styles an element has are left as they are.
- Controls: the sizes and colours Chromium gives them (`assets/default.css`), placeholders, fields
  that stand on the line with their text.
- Sliders (`node/range.rs`): `<input type=range>` with the mouse and the keys, `input` and `change`.
- The pointer (`events/driver.rs`): an event that says it goes over an element or out of it knows the
  other one (`related_node_id`), the document is entered and left as well, elements are left from the
  inside out, `preventDefault` on `pointermove` leaves `mousemove` be, and `events/pointer.rs` does
  not say `mouseenter` a second time.
- `accent-color`, which the style engine does not know: it is kept as a custom property
  (`color.rs`).
- An `<img>` that a script makes loads its picture before it is put into the page, and once.
- `<details>` hides the text in it when closed and has its triangle; `<q>` has its marks;
  `<ol type="a">` its letters.
- Rectangles that scripts ask for: inline elements are as tall as their font, table rows as wide
  as their cells.
- A selection follows the mouse over margins and past the page's edge.
- `:has()`, `:nth-child(… of …)` and the SVG properties of the style engine are on.

`Cargo.toml` has each `workspace = true` written out, no dev-dependencies, and allows all warnings,
as cargo does for a crate from git. `rustfmt.toml` keeps `cargo fmt --all` off Blitz's code.
