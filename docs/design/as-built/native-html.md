# Pages an agent showed, drawn in the native app

`html_render` and `html_preview` leave a whole HTML page behind. The web shows it in a frame. The
native app draws it itself, with [Blitz](https://github.com/DioxusLabs/blitz) (HTML, CSS and
JavaScript without a browser). No browser is started for a page, here or on the server: what Blitz
cannot show is left out or stands in a plain box (`STANDS_IN`), a line under the page names the first
such thing (`Page::lacks`), and a page that brought the worker down twice says that it could not be
drawn, with "Try again".

## Parts

- `native/crates/page` (`talia-native-page`): one open page. `Page::open` puts the app's colours and
  fonts into the text, parses, lays out and runs it; `input` is what a person does; `told` is what the
  page wants of the app (cursor, link, copy, paste, words of a `title`); `changes` and `paint` give
  the rows that look different and their pixels. Nothing is ever fetched. Time is the caller's.
  `prelude.js` has the browser functions Blitz's scripts lack; those for sound are there and silent.
  What a person does is heard as in a browser: from the window down to the element meant and up again
  (`vendor/blitz-vibey-script/src/runtime/events.rs`). A page that observes sizes or has `<details>`
  is asked after each layout (`Page::lay_out`, `laid`), so that a chart in a tab is drawn when the tab
  is opened. While a page gets another width, its window is as tall as at first.
- `canvas.js` and `canvas/`: `<canvas>` with `getContext("2d")`, `OffscreenCanvas` and `ImageBitmap`.
  The objects scripts see are JavaScript and remember what was set; each drawing goes through
  `__blitz_host` (`vendor/blitz-vibey-script`) into a recorded scene, which is painted when the page
  or a script looks at it (`getImageData`, another canvas), with the painter pages have. What a
  script asks for is bounded, because the painter takes any number at its word: far points, thin
  dashes, wide shadows, clips in clips, and 64 million pixels in all. Boa does not say which canvases
  a script has let go of, so the ones longest unused and not in the page are emptied first; a page
  that asks for such a one again when it is opened says that it lacks it.
- `Unsupported` is what a page lacks, and the rest of it is shown: elements and styles without a counterpart (`<video>`, `<select>`,
  a slider that is styled part by part, container queries, 3D), WebGL and filters on a canvas, an
  address outside the page (`//cdn…` too), a script that fails or never ends. A file beside the page
  (`css/style.css`) is not outside: a browser that has the same text cannot find it either.
- `native/crates/app/src/page`: the worker, `talia-native --page-worker`. One process for all pages
  of a server, as the PDF view has one: asked on its standard input, answers on its output
  (`wire.rs`). It names the page it works on (`Said::At`), also for a timer, layout and painting, and
  is killed when it is busy for longer than `PATIENCE` without a word; the page it named is to blame.
  It may use 4 GiB of address space (not on a Mac) and has no environment. A panic over a page only
  ends that page.
- `app/own_page.rs`: which pages are open, their strips (512 rows of the screen each), what is
  painted. Only strips on the screen and next to it are; those of
  other pages take 16 MB at the most (`KEPT`). Of pages that nobody pressed anything in, three stay
  open off the screen (`MOST_IDLE`), of the others 24.
  After 30 seconds without a page on the screen the process ends (two minutes when one was used), and at once when its server is put
  aside. The pages of a pane that closes are closed with it. A page that brought the process down
  twice is not opened again until "Try again" is pressed; when the process ends by itself three times
  in a row before anything was painted, or cannot be started, no page is.
- `app/page_room.rs`: the room a page has before it is drawn, so that nothing moves when it is. How
  tall each page was is kept on the device (`page-heights.json`: attachment, width, and a digest of
  the look, the scale and the app's version; only as the page is when nobody has touched it). A
  thread that opens with a page on the screen whose height is not known stays blank until that page
  is laid out, for 300 ms at the most (`LIMIT`); pages next to the screen wait for those on it. The
  other pages of an open thread are laid out behind it, one at a time and the nearest first, and
  closed again. A new width counts once it stood for half a second (`REST`): then the pages that are
  open and not on the screen are told of it, and keep what was done in them. The line that says what
  a page lacks takes room too, so it is kept with the height. A height that is not kept is guessed from those the server measured, without the
  web app's cap, because a page is drawn whole here.
- `own_page_view.rs`: strips as `Pixels`, one of theirs to one of the screen's, and the mouse, wheel
  and keys to the page. Keys are the app's, but for a field for text, the arrows of a focused slider
  and a page whose script listens for keys (`Told::Typing`, `Told::Keys`). `page_look.rs` turns the
  app's look into the page's CSS variables.
- `native/vendor/{blitz-dom,blitz-paint,blitz-vibey-script,parley_web}`: Blitz with what the pages
  needed; each `README.md` lists the differences.

A page may open a link, write to the clipboard or read it only right after a press in it.

## What was measured

Against Chromium 159, 185 pages of real conversations at 728 pixels, on the devbox: all are drawn
here. Their pictures were compared, and the places of all elements for 180 of them.

`tests/pages` has nine made-up pages with the places Chromium gives their elements at two widths
(`record.mjs` makes them anew); `tests/it` holds the crate to them. `canvas.html` draws all that can
be drawn on a canvas and writes down the colours of it, which are held against Chromium's.
`events.html` says in a comment what is done to it, there and here, and writes down who heard it;
`sizes.html` what a `ResizeObserver` is told, and `<details>`.

From the page's text to its pixels at two per point: 12 ms in the median of 180, 92 ms at the 95th
percentile, 229 ms at most. A replay on two canvases takes 10 ms for each picture, 150 round bodies
that move 40. On 56 pages: 16 ms here, 219 ms in a Chromium that is kept open, 720 ms with a new one
for each picture, as the server does it. A mouse move costs 0.01 ms, painting what it changed 20 ms
at worst on the median page. The process has 30 to 50 MB with a page open. The app's program is 32 MB
larger for it on Linux (167 instead of 135), 12 MB when compressed.

Starting the script engine takes some 45 ms, all else of a usual page a few, so the worker has an
engine ready before the next page comes (`engine.rs`), and starts when a page's text is asked for.

A thread with eight pages that have scripts, all of unknown height, opened at its end (`page_jump.rs`,
the ignored test; the app is a debug build, its worker a released one):

| | words before | words now | pages drawn | moved before | moved now |
|---|---|---|---|---|---|
| never seen, server answers in 2 ms | 27 ms | 118 to 156 ms | with the words | 94 points | 0 |
| never seen, 40 ms | 26 ms | 191 ms | with the words | 94 | 0 |
| never seen, 400 ms | 19 ms | 315 ms | 972 ms | once | once |
| app started anew, 2 to 400 ms | 20 ms | 63 to 78 ms | 186 to 976 ms | 94 | 0 |
| opened again, after a thread of another width | 16 ms | 57 ms | with the words | 0 | 0 |

A page with a script needs an engine of its own, and one waits: the first page takes 4 ms in a worker
that rests, each one right after it 60 to 70. In a worker that only starts the first takes 80.

Only this moves still: a page nobody has seen here, of a server that takes longer than the thread
waits, when the height it was measured to have is not the one it gets.

## Known differences to a browser

- `position: relative` does not move inline text; `backdrop-filter` does nothing; a wavy underline
  is flatter; a field without a width has another one with Inter.
- `getBoundingClientRect` leaves out `transform`.
- `<sup>` and `<sub>` are a pixel nearer to the line.
- What a script puts into the page is looked at once, when the page is opened: a `<select>` that a
  press or a timer brings later is drawn as well as it goes.
- A page has no scroll of its own: it is as tall as it is, also when enlarged.
- A canvas: `toBlob` gives none, `toDataURL("image/jpeg")` is a PNG, small capitals are plain
  letters, colours in other spaces are read back as sRGB, a line of more than 100,000 dashes is
  drawn whole, and a trail that is covered with thin ground again and again stays faintly visible.
- The app gives a page the wheel only over a part that scrolls: a script that zooms with it over a
  drawing hears nothing.
- The system's colours (`Canvas`, `ButtonFace`) have other shades. A slider does not stop at the marks
  of its `<datalist>`.
- Events: one of the mouse without a press does not say which keys are held, `repeat` of a key is
  always false, and what an element has as `onclick` is heard after its listeners, whichever came
  first. `<img onload="…">` in the page's text does not run. An event that a script makes has the
  fields it is given and no others (`clientX` is not 0). An element that hides itself under the mouse
  is not told that the mouse left it, and what is under one that goes away while it is pressed is
  clicked.
- There is no `FormData`, `Blob`, `FileReader` or `checkValidity`.
- No sound: `AudioContext` and `Audio` do nothing, so that a game with sounds runs without them.

A page of the server stands on the app's ground (its own style says `background: var(--background)`),
so dark words without a ground cannot be read in the dark, here and in the web app alike. Only one
with `color-scheme: light` and no background is on white there, and so it is here (`Page::record`).

## Surprises

- Rune's `Color` is linear light. The app had told the server's browser linear numbers as if they
  were sRGB, so pictures stood on a darker ground than the chat (`page_look::css`).
- `tx.scale()` has the interface zoom in it, so pixels divided by it are points at any zoom.
- Blitz asks for a redraw after every event of a page with scripts; that is not a change
  (`Page::input`).
- Blitz tells each `requestAnimationFrame` the time 16. What moves by the difference stood still
  (`prelude.js`).
