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

The live count comes from `/status.json`, which the worker answers (`example-status.json` is what it looks like). `src/status.js` puts it on the page: the percentage and the guesses in the cut, as many marks awake on the wall as there are calls answered, what is counted, and the download buttons as soon as `downloads` has entries. An entry may say `"kind": "app"` or `"server"`, and `"signed": true`; only links to this repository's releases are shown. `node site/check.mjs out status` tries it late, failed, old, finished, odd and with downloads.

Without the script the page shows the numbers it was drawn with, and their date: `numbers.json` for the wall, the table in `src/index.html` for the speed. The table is not live. When it is measured again, change it, its date and its heading.

The font is Archivo, under the SIL Open Font License (`src/archivo-LICENSE.txt`).
