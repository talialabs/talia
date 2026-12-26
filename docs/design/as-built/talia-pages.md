# talia-pages

The picture of `html_preview` and the heights of `html_render`, without a browser. Decided on December 25, 2026:
Chromium is not started to draw HTML. Upstream uses a headless Chromium (`htmlRender/headlessChrome.ts`).

- `native/crates/page` (docs/design/as-built/native-html.md) lays out, runs and paints the page, as in the native app. It is
  a path dependency into the other workspace: `Cargo.toml` here repeats the `[patch]` of `native/Cargo.toml`, and
  `scripts/ci-kept`, `native/scripts/cut/server-key` and `scripts/check-changed.sh` count its files as the server's.
- One process for each call: the server's program again with `__draw-page` (`child.rs`), with no environment but where fonts
  are, 4 GiB of address space, 30 s of processor time; killed after 20 s (picture) or 6 s (heights), with its caller and
  with the server. Two at once. The page comes on its standard input.
- The heights: the page opened anew at each width. The picture: one second of the page's own time later, in steps of 50 ms,
  so that what fades in is there; at most 4000 pixels.
- The theme that talia-mcp puts behind the address becomes declarations on the root (`look.rs`).
- Fonts (`data/fonts`): Inter and, for a machine without one, IBM Plex Mono; on a Mac the system's.

## Not as upstream

- **Nothing is fetched**: a picture or script on the internet is missing, and the console of `html_preview` says so.
  The web app's frame fetches it.
- What the native app shows as a plain box (video, frames) is one here, and is named in the console.
- The words of uncaught errors are the engine's (`Uncaught JS error in …`), objects are written out where Chromium says
  `Object`, and a page is told a window 600 pixels tall, not 800.
- A picture that fails says "The page could not be drawn: …", not "Headless Chrome could not …".

`tests/fixtures/render.json` has upstream's heights for pages of plain boxes (`tests/upstream/render.record.ts`).
