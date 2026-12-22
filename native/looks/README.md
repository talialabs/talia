# Does the native app look like the web app?

    native/looks/looks                 # build the app, draw both, compare, write the pages
    native/looks/looks --only thread   # one scene (may be repeated)
    native/looks/looks --update        # accept the numbers, also worse ones

The pages are written to `native/target/looks/index.html`. One scene takes about ten seconds, the
data about thirty.

## The same data on both sides

`data.mjs` starts the talia server with a scripted `claude` (`claude.mjs`) in a temporary home and
makes three invented projects and eight threads (`turns.mjs`). The server's clock is moved by
`clock.c`, so every run writes the same times, and stands still while the pictures are taken: the
web app measures ages against the server's clock. Chromium draws the web app (`web.mjs`), the
native app draws itself without a window (`app.mjs`, scene `live`), both at 1360x860, scale 2.
`scenes.mjs` says which thread a scene opens and what it unfolds.

Needed besides the upstream environment: a C compiler, and a built redesigned web app
(`--web`, default `~/talia-restart/last-good/web-redesign`). The server is `target/debug/talia`,
or `~/talia-restart/last-good/talia` when that is not built.

## What is compared

Letters are drawn differently by a browser and by the app, so they are compared as facts, not as
pixels.

- **Texts** are paired by their words in reading order (then by part of the words, then by place).
  Per pair: x, baseline, width, size, weight, colour. A text is *off* when x, baseline, width or
  size differ by more than 1 point. Highlighted code has no one colour and none is compared.
- **Outside text:** every text's rectangle, of both sides, is painted flat in both pictures. A pixel
  then differs when no pixel within one point-pixel of the other picture is within 6 of it.
- **Boxes** that both should have: sidebar, cards, tab, conversation, message field, send button,
  the boxes around code and tables. Place, size, corner radius, fill.

The table of a page is ordered by how much a person would notice each row. That order is a rule of
thumb in `page.mjs`: how far, over how many words, how strong. A difference that four or more texts
share is one row, and so are texts that only one side has and that stand together.

## The numbers that may only fall

`numbers.json` holds, per scene and theme, the share of differing pixels outside text (percent) and
the number of texts that are off. A run that makes either worse fails; `--update` writes them.
They are those of one machine: another browser or font renderer gives others.

## What it does not see

- Hover, focus, motion, scrolling: only still pictures.
- A text the web draws with no DOM text (an image), and text the app's tree does not list.
- The page's own traffic lights and window frame.
