# talialabs.dev

The front page, and a few pages to read (`src/pages/`, one file each: title, description and name, then its text; `src/page.html` is around them, and `build.mjs` lists them for the menu and `sitemap.xml`). What they say has to be true of the newest version.

The front page is the mark: its one cut runs across the whole screen, and scrolling opens it. Inside is the app. Below stand the agents it runs, then five things it does, each with a close-up of the real app on a slab with the slope of the cut, and the download. It says what a person gets; numbers about how far talia is are on the page about T3 Code.

- `public/` is what goes online, as it is. `_headers` is read by Cloudflare Pages.
- `src/` and `numbers.json` are what it is made from. The marks come from `docs/design/logo/`.

```sh
node site/build.mjs       # writes public/, needs only Node
node site/pictures.mjs    # card.png and the icons, needs a browser; only when they change
node site/check.mjs out   # pictures at eight sizes, and checks: errors, sideways scrolling, layout shift
```

The last two need `PLAYWRIGHT` (the path of a `playwright-core`) and `CHROME` (the path of a Chromium).

The buttons go to `/download/mac` and `/download/linux`. The worker reads the feed of this repository's releases (`releases.atom`) and leads to `talia-mac-app-arm64.dmg` or `talia-desktop-linux-x64.tar.gz` of the newest version that has it (Linux comes about an hour later), `v0.1.0` or `v0.1.0-rehearsal.21`; other tags are trials. Without one it leads to the page of all releases. So a new version needs no new page and no file that somebody changes. `/status.json` is the live count (`example-status.json` is what it looks like); the page does not show it any more.

The picture of the app is the app's own drawing of its scenes `light` and `dark` (`native/crates/app/src/scenes.rs`, invented data). After each published version `.github/workflows/site-pictures.yml` has that version draw it anew and puts the pictures on the branch `site-pictures`; the worker takes them from there for `/app/*.webp`. `src/app/` holds those that came with the page, for when that branch does not answer. So the page shows the app as it is, and nobody deploys anything for it. `site/app-pictures` does the drawing.

The close-ups (`src/app/list-*.webp` and so on) do not follow by themselves: `site/close-ups <talia-desktop>` draws them anew.

The page needs no script to be read. Its numbers have a date: `numbers.json` for the calls, the table in `src/pages/t3-code.html` for the speed. When one is counted or measured again, change it, its date and its heading.

`robots.txt` and `sitemap.xml` tell search engines about the page, and the block `application/ld+json` in `src/index.html` gives them its name. Cloudflare can put its own lines in front of `robots.txt`; look at the live file after a deploy.

The font is Archivo, under the SIL Open Font License (`src/archivo-LICENSE.txt`).
