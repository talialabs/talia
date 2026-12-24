# parts-video

One video per change of a part: ours on the left, the web app's on the right, the same moment of
each, slowed down, with the measured times and distances drawn under them.

    node make.mjs --gallery <parts-gallery program> --web <web app checkout> --out <directory>
      [--only threads,switch,messages]

The program is the gallery of `crates/parts` (from `native/`):

    ../scripts/heavy cargo build --locked -p talia-native-parts --features tooling --bin parts-gallery

Both sides are stepped on a clock of their own, 120 moments a second: ours by Rune's headless
stepper, the web's by setting `currentTime` of the browser's animations. Wall time plays no part.

| side | what is real | what is made up |
|---|---|---|
| thread list | `Sidebar.motion.ts` of the web app at `6deba9acf3` | the rows |
| switch | `components/ui/switch.tsx` and `index.css` of refurnish | the page, and `cn` |
| messages | `components/ui/toast.tsx` and `index.css` of the web app at `6deba9acf3`, over Base UI | what the messages say; what the component asks the app (the open thread, the clipboard, translation) |

refurnish did not change `Sidebar.motion.ts`, and its base is older than that commit, so the list
follows the commit.

Needs Node 22.13 or later, `ffmpeg`, a headless Chromium (`PARTS_CHROME`, else the newest one
Playwright has downloaded), a checkout of the web app with its packages installed (`--web`) and one
of refurnish (`--look`). Nothing is installed and neither checkout is written to. The browser gets a
profile of its own, which is deleted when it closes.

What a scene is, its rows and its changes: `scenes/*.json`, read by both sides. A picture that is
not the scene's size stops the video: it would be drawn stretched.

`measure.mjs` says how the table is counted. "goes" is how far a row's top or a knob's left edge
travels in points while it can be seen. A message's place is its left edge in the scene.
