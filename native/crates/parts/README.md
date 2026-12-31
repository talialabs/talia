# The app's shared parts

A button, a menu, a switch or a list is made here once and looks and moves the same wherever it
stands. The crate knows no thread and no server. `rune-kit` is under it: where the kit has a part,
that is used, and only its look is set here.

Which part and which value to take when, what is missing, and where talia differs from the web app:
`docs/design/design-system.md`.

## Values

`src/values.rs` is written by `native/scripts/part-values`, never by hand. The script reads each
value out of the web app's own code at the commit the app follows; refurnish lies on top for what it
adds (the heights 28 and 32, 100 ms under the pointer, 160 ms to open, the soft shadow). Behind
each value stands the file and the line it is from. The colours are the app's (`Paint`).

- A new value: a line in the script's list, then run it. A size or a time that is written out in
  a part is a mistake, unless the comment beside it says why the web app has none.
- `ease-out` is two curves: the browser's (`out`) and the class of that name (`quick`).
- `part-values --check` runs in CI. It is red when the file was changed by hand, and when a
  comparison with the web app is at another commit than the values.

## What moves, and when

- What the person does (a press, a key, the pointer) moves by itself.
- What a server says or a timer brings lands at once. The places whose change is to be seen ask
  for it in one place of the app (`app/news.rs`), and in that drawing everything else is held
  still (`news::News`). Those are the list of threads, the messages over the window, and the offer to undo.
- One exception: a surface that changes its size (`surface.rs`) glides also on a server's news, as
  the pill above the composer does. Its content is at its new place at once, its bottom edge stays,
  and `still_since` keeps a press off it while it moves.
- Never moves: a list that is loaded, that comes whole again, or that is another server's; words
  that are streamed; anything while the person drags.
- A menu floats. It never pushes what is under it.
- What approves, sends, stops or deletes takes no press while it moves, and never comes under the
  pointer by a movement that somebody else caused. A row that leaves takes no press, key or focus.
- A row that would cross the others fades out where it was and in where it lands.
- "Reduce motion" is the system's, and is followed: things are there at once, or fade.
- A part at rest asks for no frame: a movement ends, and the asking with it. A window that is
  covered or hidden draws nothing.
- What repeats (a spinner, the sign of a thread that works) draws only its own small place, never the
  row, the list or the window it is in.

## Buttons

The app had 484 buttons made by hand (`.role("button")`) and 310 of the kit's on 25 December 2026.
Those made by hand come down to five forms:

| form | how many | the part |
|---|---|---|
| an icon alone, a square of 16 to 32 | 174 | `IconButton`, `Ghost` |
| words, often with an icon or an arrow; a ground under the pointer | 98 | `Button`, `Ghost` or `GhostMuted` |
| words with a line around them, or on a ground | 34 | `Button`, `Outline` or `Secondary` |
| words alone, without room around them | 39 | none yet |
| a whole row, a card, a heading or a picture that is pressed | 139 | no button: a later part |

The kit's are `Default` (its `Contrast` and `Submit`), `Secondary` (`Neutral`), `Outline`, `Ghost`,
`Warning`, and `Destructive` or `DestructiveOutline` (`Danger`).

- They are moved area by area; the small ones of the settings are done, 452 by hand are left in all.
  The app makes none of the kit's itself any more, and `crates/app/tests/it/parts_only.rs` is red
  when one comes back (`From<ButtonVariant>` is for the places that still name its kinds).
  `crates/app/tests/it/buttons_by_hand.txt` has the most each file may have; a test is red when
  one has more, never when it has fewer. `scripts/buttons-by-hand` lowers the numbers to what is
  there: run it when an area has moved over. A whole row or card that is pressed has no part yet:
  for one of those the number is raised by hand.
- The boxes and colours are measured on refurnish's button in a browser, not read:
  `tests/web/buttons.json`, by `tools/parts-video/web-buttons.mjs`. Which of two classes wins is
  seen only there: at desktop width an icon is 16 also where its size names another.
- The web app gives many an icon a size of its own at the place; `icon_size` is for those.
- At work (`loading`) a button keeps its size, its place and the keyboard: what turns takes the place
  of its icon, or of the words where it has none. `turning` is for one that gives up what goes on
  ("Skip cleanup"): it looks the same, not dimmed, and is still pressed.
- `icon_color` is for an icon whose colour says something, as the red one that stops a recording.
- `Outline` is the app's own and not refurnish's, which fills it.

## One of a few, several of a few

`Segmented` (one is on), `Chips` (several can be) and `ChoiceCard` (one with a picture or a sentence).

- What each is to who hears the screen, and what the keys do, is `rune-headless`'s: radios in their group
  or checkboxes, one stop for Tab, then the arrows, Home and End. As in the web app the arrows choose
  among cards (`no_focus_follows()` stops that), and among segments and chips they only go, and Space
  and Enter choose. `arrows_choose()` is for segments whose choice only shows something: an arrow
  passes over all that lie between.
- Boxes and colours are measured: `tests/web/choices.json`, by `tools/parts-video/web-choices.mjs`. The
  box is the web app's; the grounds are refurnish's, which are flat. The words are 13, not its 14.
- Without room they go on to a next line, and longer words wrap; nothing is cut.
- One that cannot be chosen says why (`unavailable`) and is still reached by the keyboard, and so are
  segments that are all switched off for the moment (`Segmented::disabled`): the keyboard is not lost.
- The kit's `SegmentedControl` is left in seven files, and radios by hand in more: the numbers of
  `choice` in `crates/app/tests/it/by_hand.txt`.

## A new part

1. One file with its sizes, its states and its movement. It takes a `Paint` and gives back an `El`;
   the caller sets its key, its name and what a press does.
2. A test on the manual clock (`tests/moves.rs`): what is seen at the start, in the middle, at the end; and
   that no frame is asked for after it, nor in a covered window.
3. A page in the gallery with every state: at rest, under the pointer, pressed, with the keyboard, chosen,
   switched off, loading, open; light and dark; long words; narrow.
4. The same change recorded here and in the web app, side by side. Red from one frame (17 ms), one
   point, or a tenth of opacity.
5. Somebody other than its builder looks at the frames and writes down what they saw.

## Approved pictures

`pictures/` has each part in each state, and each change at its start, middle and end, as CI's Linux
machine draws it. `pictures.mjs` is red when a picture looks otherwise, or a part asks for a frame at
rest. No CI job runs it yet, so run it before a pull request that touches a part. A
look that changed on purpose brings its new pictures in the same commit; the lead who merges opens
them and says so. How: `tools/parts-video/README.md`.
