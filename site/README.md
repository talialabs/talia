# talialabs.dev

One page. The page is the mark: its one cut runs across the whole screen, and scrolling opens it. Inside is the app. Below are what it does, the first steps, and each of the web app's calls as a small mark, awake if talia answers it.

- `public/` is what goes online, as it is. `_headers` is read by Cloudflare Pages.
- `src/` and `numbers.json` are what it is made from. The marks come from `docs/design/logo/`.

```sh
node site/build.mjs       # writes public/, needs only Node
node site/pictures.mjs    # card.png and the icons, needs a browser; only when they change
node site/check.mjs out   # pictures at eight sizes, and checks: errors, sideways scrolling, layout shift
```

The last two need `PLAYWRIGHT` (the path of a `playwright-core`) and `CHROME` (the path of a Chromium).

The button goes to `/download/mac`. The worker sends that on to the entry of `/status.json`'s `downloads` that is a `talia-mac-app-arm64.dmg` of this repository's releases, and to the page of all releases while there is none. So a new version needs no new page, but the page goes online only when there is a release. `/status.json` is the live count (`example-status.json` is what it looks like); the page does not show it any more.

The page needs no script to be read. Its numbers have a date: `numbers.json` for the wall, the table in `src/index.html` for the speed. When one is counted or measured again, change it, its date and its heading.

The font is Archivo, under the SIL Open Font License (`src/archivo-LICENSE.txt`).
