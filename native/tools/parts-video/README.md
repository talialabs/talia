# parts-video

One video per change of a part: ours on the left, the web app's on the right, the same moment of
each, slowed down, with the measured times and distances drawn under them.

    node make.mjs --gallery <parts-gallery program> --web <web app checkout> --out <directory>
      [--only threads,switch,messages]

The program is the gallery of `crates/parts` (from `native/`):

    ../scripts/heavy cargo build --locked -p talia-native-parts --features tooling --bin parts-gallery

The surface is compared with refurnish's pill in refurnish's own running app, which `make.mjs` does
not start by itself: name it, `--only surface`, and give the directory of `refurnish-up` in
`PARTS_REFURNISH` (`web-surface.mjs` says more).

Both sides are stepped on a clock of their own, 120 moments a second: ours by Rune's headless
stepper, the web's by setting `currentTime` of the browser's animations. Wall time plays no part.

| side | what is real | what is made up |
|---|---|---|
| thread list | `Sidebar.motion.ts` of the web app at `6deba9acf3` | the rows |
| switch | `components/ui/switch.tsx` and `index.css` of the web app at `6deba9acf3`, over Base UI; a press is the browser's mouse | the page, and `cn` |
| messages | `components/ui/toast.tsx` and `index.css` of the web app at `6deba9acf3`, over Base UI | what the messages say; what the component asks the app (the open thread, the clipboard, translation) |
| surface | the frame of refurnish's `ComposerActivityPill` in its running app: size, coming, going and the fade of what is new | a plain box of the scene's sizes in the place of what the pill says |

Needs Node 22.13 or later, `ffmpeg`, a headless Chromium (`PARTS_CHROME`, else the newest one
Playwright has downloaded) and a checkout of the web app with its packages installed (`--web`).
Nothing is installed and the checkout is not written to. The browser gets a
profile of its own, which is deleted when it closes.

What a scene is, its rows and its changes: `scenes/*.json`, read by both sides. A picture that is
not the scene's size stops the video: it would be drawn stretched.

`measure.mjs` says how the table is counted. "goes" is how far a row's top or a knob's left edge
travels in points while it can be seen. A message's place is its left edge in the scene.
Under each of our changes stands how many frames are still asked for a second after it ended: 0 is
right, anything else is red.

## Every part in every state

    node pictures.mjs --gallery <parts-gallery program> [--only switch] [--out <directory>]
      [--update]

`parts-gallery states` draws each part at rest, under the pointer, pressed, with the keyboard,
switched off, light and dark, long and narrow, and each change at its start, middle and end.
`pictures.mjs` compares them with the approved ones in `crates/parts/pictures/`, and counts the
frames a part asks for at rest. No CI job does this yet: run it on the kind of machine the approved
pictures were drawn on (Linux, x86-64), since fonts and graphics differ between machines. What it
drew is in the `--out` directory. Who changed a look on purpose takes those into the folder (`--update` does the
same from a run here), and the commit with them is what gets approved: the lead who merges opens the
pictures that changed and says so.

The button's boxes and colours are not looked at but measured, on refurnish's own button in a browser.
`crates/parts/tests/button.rs` holds ours against the answers, which are written again by

    node web-buttons.mjs --repo <web app checkout> --refurnish <refurnish checkout>

The segments, the chips and the choice card are measured the same way, for `tests/choices.rs`, by
`web-choices.mjs` with the same arguments.

The same for the menu and the select, held by `crates/parts/tests/menu.rs`:

    node web-menus.mjs --repo <web app checkout> --refurnish <refurnish checkout>

The same for a dialog to search in (`crates/parts/tests/command.rs`):

    node web-command.mjs --repo <web app checkout> --refurnish <refurnish checkout>

The same for a dialog and a question (`crates/parts/tests/dialog.rs`), in a usual window, a narrow and
a low one:

    node web-dialog.mjs --repo <web app checkout> --refurnish <refurnish checkout>

The same for the badge, with refurnish's key (`crates/parts/tests/badge.rs`):

    node web-badges.mjs --repo <web app checkout> --refurnish <refurnish checkout>

The steps of a window are the web app's alone (`crates/parts/tests/steps.rs`):

    node web-steps.mjs --repo <web app checkout>

For the eye, the states of the switch and the checkbox beside the web app's own:

    node web-states.mjs --repo <web app checkout> --out <directory>
    node sheet.mjs --ours <pictures> --web <directory> --out <directory>
