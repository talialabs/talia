# talialabs.dev

One page. The page is the mark: its one cut runs across the whole screen, and scrolling opens it. Inside is the app. Below, each of the web app's calls is a small mark, awake if talia answers it.

- `public/` is what goes online, as it is. `_headers` is read by Cloudflare Pages.
- `src/` and `numbers.json` are what it is made from. The marks come from `docs/design/logo/`.

```sh
node site/build.mjs       # writes public/, needs only Node
node site/pictures.mjs    # card.png and the icons, needs a browser; only when they change
node site/check.mjs out   # pictures at eight sizes, and checks: errors, sideways scrolling, layout shift
```

The last two need `PLAYWRIGHT` (the path of a `playwright-core`) and `CHROME` (the path of a Chromium).

When the numbers in the main README change, change `numbers.json` (the wall and its text) and the table in `src/index.html`, with their dates.

The font is Archivo, under the SIL Open Font License (`src/archivo-LICENSE.txt`).
