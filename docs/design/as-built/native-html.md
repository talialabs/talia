# Pages an agent showed, drawn in the native app

`html_render` and `html_preview` leave a whole HTML page behind. The web shows it in a frame. The
native app draws it itself, with [Blitz](https://github.com/DioxusLabs/blitz) (HTML, CSS and
JavaScript without a browser), and falls back to the server's picture of it
(`crates/talia-preview`, "A page an agent showed, run" in [native.md](native.md)) for a page Blitz
cannot show as a browser does.

## Parts

- `native/crates/page` (`talia-native-page`): one open page. `Page::open` puts the app's colours and
  fonts into the text, parses, lays out and runs it; `input` is what a person does; `told` is what the
  page wants of the app (cursor, link, copy, paste, words of a `title`); `changes` and `paint` give
  the rows that look different and their pixels. Nothing is ever fetched. Time is the caller's.
  `prelude.js` has the browser functions Blitz's scripts lack.
- `Unsupported` refuses a page: elements and styles without a counterpart (`<canvas>`, `<video>`,
  `<select>`, container queries, 3D), an address outside the page, a script that fails or never
  ends.
- `native/crates/app/src/page`: the worker, `talia-native --page-worker`. One process for all pages
  of a server, as the PDF view has one: asked on its standard input, answers on its output
  (`wire.rs`). It names the page it works on (`Said::At`), also for a timer, layout and painting, and
  is killed when it is busy for longer than `PATIENCE` without a word; the page it named is to blame.
  It may use 4 GiB of address space (not on a Mac) and has no environment. A panic over a page only
  refuses that page.
- `app/own_page.rs`: which pages are open, their strips (512 rows of the screen each), what is
  painted. Only strips on the screen and next to it are; those of the last eight pages are kept.
  After two minutes without a page on the screen the process ends, and at once when its server is put
  aside. The pages of a pane that closes are closed with it. A page that brought the process down
  twice is the server's picture for as long as the app runs; when the process ends by itself three
  times in a row before anything was painted, all pages are.
- `own_page_view.rs`: strips as `Pixels`, one of theirs to one of the screen's, and the mouse, wheel
  and keys to the page. `page_look.rs` turns the app's look into the page's CSS variables.
- `native/vendor/{blitz-dom,blitz-paint,parley_web}`: Blitz with what the pages needed; each
  `README.md` lists the differences.

A page may open a link, write to the clipboard or read it only right after a press in it.

## What was measured

Against Chromium 159, 181 pages of real conversations at 728 pixels, on the devbox: 179 are drawn
here, 2 are refused (`<canvas>`, a script file that is not there). The places of all elements and the
pictures were compared for 180 of them.

`tests/pages` has six made-up pages with the places Chromium gives their elements at two widths
(`record.mjs` makes them anew); `tests/it` holds the crate to them.

From the page's text to its pixels at two per point: 13 ms in the median of the 179, 90 ms at the 95th
percentile, 242 ms at most. On 56 of them: 16 ms here, 219 ms in a Chromium that is kept open, 720 ms
with a new one for each picture, as the server does it. A mouse move costs 0.01 ms, painting what it
changed 20 ms at worst on the median page. The process has 30 to 50 MB with a page open. The app's
program is 32 MB larger for it on Linux (167 instead of 135), 12 MB when compressed.

Starting the script engine takes some 45 ms, all else of a usual page a few, so the worker has an
engine ready before the next page comes (`engine.rs`), and starts when a page's text is asked for.

## Known differences to a browser

- `position: relative` does not move inline text; `backdrop-filter` does nothing; a wavy underline
  is flatter; a field without a width has another one with Inter.
- `getBoundingClientRect` leaves out `transform`.
- `<sup>` and `<sub>` are a pixel nearer to the line.
- What a script puts into the page is looked at once, when the page is opened: a `<select>` that a
  press or a timer brings later is drawn as well as it goes.
- A page has no scroll of its own: it is as tall as it is, also when enlarged.

## Surprises

- Rune's `Color` is linear light. The app had told the server's browser linear numbers as if they
  were sRGB, so pictures stood on a darker ground than the chat (`page_look::css`).
- `tx.scale()` has the interface zoom in it, so pixels divided by it are points at any zoom.
- Blitz asks for a redraw after every event of a page with scripts; that is not a change
  (`Page::input`).
