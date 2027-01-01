# talialabs.dev

The front page, and a few pages to read (`src/pages/`, one file each: title, description and name, then its text in sections; `{{picture name: what it shows}}` puts in a close-up, `{{races}}` the bars of `src/races.html`; `src/page.html` is around them, and `build.mjs` lists them for the foot of each page and `sitemap.xml`; the head has only the docs and GitHub). What they say has to be true of the newest version.

The front page is the mark: its one cut runs across the whole screen, and scrolling opens it. Inside is the app. Below stand the agents it runs, four of them at work in split panes, the benchmark, other machines, account limits, and the download. Show what others do not have: a list or a diff has everybody. The pictures stand on a slab with the slope of the cut.

- `public/` is what goes online, as it is. `_headers` is read by Cloudflare Pages.
- `src/` and `numbers.json` are what it is made from. The marks come from `docs/design/logo/`.

```sh
node site/build.mjs       # writes public/, needs only Node
node site/pictures.mjs    # card.png and the icons, needs a browser; only when they change
node site/check.mjs out   # pictures at eight sizes, and checks: errors, sideways scrolling, layout shift
```

The last two need `PLAYWRIGHT` (the path of a `playwright-core`) and `CHROME` (the path of a Chromium).

The buttons go to `/download/mac` and `/download/linux`. The worker reads the feed of this repository's releases (`releases.atom`) and leads to `talia-mac-app-arm64.dmg` or `talia-desktop-linux-x64.tar.gz` of the newest version that has it (Linux comes about an hour later), `v0.1.0` or `v0.1.0-rehearsal.21`; other tags are trials. Without one it leads to the page of all releases. So a new version needs no new page and no file that somebody changes. `/status.json` is the live count (`example-status.json` is what it looks like); the page does not show it any more.

The picture of the app is the app's own drawing of its scenes `shop` and `shop-dark` (`native/crates/app/src/panes_scenes.rs`, and the list beside them in `shop_list.rs`; invented data). After each published version `.github/workflows/site-pictures.yml` has that version draw it anew and puts the pictures on the branch `site-pictures`; the worker takes them from there for `/app/*.webp`. `src/app/` holds those that came with the page, for when that branch does not answer. So the page shows the app as it is, and nobody deploys anything for it. `site/app-pictures` does the drawing.

The close-ups (`src/app/panes-*.webp` and so on) do not follow by themselves: `site/close-ups <talia-desktop>` draws them anew.

Scrolling stays smooth on slow devices as long as what follows the scroll only slides or stretches (`translate`, `transform`): the browser then moves finished layers by itself, even while the page is busy. A `clip-path`, a size or a colour that follows the scroll is painted again at each step. Browsers without `animation-timeline` get the same movement from `page.js`. Each close-up has a `-small` one for phones and plain screens, because a picture takes 4 bytes a pixel once it is unpacked.

The page needs no script to be read. Its numbers have a date: `numbers.json` for the calls that talia answers. When they are counted again, change them and the date.

Everything about speed comes from one run of `bench/apps` in `benchmarks.json`: the page of the benchmarks with each round (`src/pages/benchmarks.html`), the tables of `src/pages/t3-code.html` and `src/pages/linux.html` (`{{row mac: the row of the run = the words on the page}}`) and the bars on the front page (`src/races.html`), with their lengths, versions and dates. The table in the README of the repository comes from it too. Only whole runs count, never rows of different runs. When a number was wrong, it goes into "What we had wrong" on the page of the benchmarks.

```sh
site/refresh take [run]   # the newest whole run on main (or this one): a new branch with its numbers, everything built; needs ffmpeg
site/refresh deploy       # after the merge: puts origin/main online and compares every page; needs a signed-in wrangler
```

A run starts every night at 05:00 UTC, and a scheduled task takes it over in the morning, merges and deploys. `take` says in which rows the better app is another than before. Words that are true only of runs with the stricter rules of January 2027 (a new thread until all of it is there, 5 % on every machine, the ninth thread) stand in lines that begin with `{{stricter}}`, and what they replace in lines with `{{before}}`. `take` writes `"stricter": true` into `benchmarks.json`, and the build takes the one or the other, so the words change together with the numbers. Once such a run is on the site, the `{{before}}` lines and both marks can go.

`take` refuses a run from before those rules, one whose wheel did not keep time (`"turns"` is missing in its scroll rounds), and one in which rows are missing; after rows were renamed or taken out on purpose, `ROWS_GONE=1 site/refresh take <run>`. The build stops when a bar of the front page is of a row in which talia is not clearly better any more, when talia is not better in most rows, when a Mac is not an M1, or when a row that a page shows is missing. Then the words need a person or an agent. How often T3 Code is better and how often nobody is, the pages and the README say by themselves (`standing.mjs`).

`robots.txt` and `sitemap.xml` tell search engines about the page, and the block `application/ld+json` in `src/index.html` gives them its name. Cloudflare can put its own lines in front of `robots.txt`; look at the live file after a deploy.

The style and the script are inside of each page, so the first picture needs one answer of the server; `_headers` allows them by their hash, which `build.mjs` writes. So a style or script that is changed by hand in `public/` is blocked. On the front page the sections further down are laid out at the first sign of a visitor (a movement, a scroll, a key): a new kind of section needs its rough height in `style.css`, `--tall`.

`src/pages/privacy.html` and `terms.html` are about Talia Connect. What they promise has to be true of `connect/service`, `connect/page` and the companies behind them: whoever changes what is kept, for how long or by whom changes the page in the same pull request, with the date under "Changes". The person named there decides about both.

The font is Archivo, under the SIL Open Font License (`src/archivo-LICENSE.txt`), cut down to what the pages use: ASCII and a few signs (© · × é – — ‘ ’ “ ” …), weight 450 to 800, width 100 to 125 %. Another letter or weight needs a new cut from the whole font: `fonttools varLib.instancer Archivo.ttf wght=450:800 wdth=100:125`, then `pyftsubset` with `--flavor=woff2 --layout-features=kern,liga,mark,mkmk,ccmp,locl,tnum,rvrn`. Leave its hinting in: without it the text runs wider.
