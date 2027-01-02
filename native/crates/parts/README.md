# The app's shared parts

A button, a menu, a switch or a list is made here once and looks and moves the same wherever it
stands. The crate knows no thread and no server. `rune-kit` is under it: where the kit has a part,
that is used, and only its look is set here.

Which part and which value to take when, what is missing, and where talia differs from the web app:
`docs/design/design-system.md`.

## Values

`src/values.rs` and `src/values/` are written by `native/scripts/part-values`, never by hand. The script reads each
value out of the web app's own code at the commit the app follows; refurnish lies on top for what it
adds (the heights 28 and 32, 100 ms under the pointer, 160 ms to open, the soft shadow). Behind
each value stands the file and the line it is from. The colours are the app's (`Paint`).

- A new value: "Changing something here", below. A size or a time that is written out in
  a part is a mistake, unless the comment beside it says why the web app has none.
- `ease-out` is two curves: the browser's (`out`) and the class of that name (`quick`).
- `part-values --check` runs in CI. It is red when a value was changed, added or taken away by hand, when what it is
  made from or read at changed after it was written, and when a
  comparison with the web app is at another commit than the values.

## What moves, and when

- What the person does (a press, a key, the pointer) moves by itself.
- One exception: sending a message (`News::hold`). In its first frame the words stand in the
  conversation, whole, and the field is empty and small. A row that unfolds shows no words for a
  tenth of a second, and the server's news of the turn would cut it short. Only a conversation that
  was read further up runs to its end.
- Another: a side panel, the terminal and every other pane, the sidebar and the column with a thread's
  details open and close at once, and what the panel shows first does not fade in. Somebody opens one
  to read or type in it, and a slide with a fade kept that from them for a third of a second. T3 Code
  has none either. Settings → Appearance → "Panel animations" gives it a time, for who wants to see it
  (`Main::move_panels`, `PageTurns`). The conversation beside it is narrower in the same picture, and
  the message at its top edge stays where it is. A pane that gets another place or size is
  there at once too.
- What a server says or a timer brings lands at once. The places whose change is to be seen ask
  for it in one place of the app (`app/news.rs`), and in that drawing everything else is held
  still (`news::News`). Those are the list of threads, the messages over the window,
  the offer to undo, and the end of a conversation.
- Another: a surface that changes its size (`surface.rs`) glides also on a server's news, as
  the pill above the composer does. Its content is at its new place at once, its bottom edge stays,
  and `still_since` keeps a press off it while it moves. What belongs to another (the pill of a pane
  that shows another thread, `belongs_to`) is there at once in its own size, also what opens in it.
- Another: a picture and what stands for it while it loads (`media::stands`), and Send, Stop and
  "Resume thread", which have one place. One is there when the other goes, whatever is pressed just
  then. A picture is often here in the very frame in which the key that opened its thread is let go.
- Another: the work of a turn that ends (`app/fold_closes.rs`). Its steps go and the line that says
  how long they took is there, in one frame, but the answer under them is what one reads just then,
  and would be somewhere else in the next one: it goes up once, by an offset, in `UNFOLD`. Where the
  thread is longer than the window its end does not move at all, and one who has scrolled up keeps
  what one reads, as far as the scroll can take up what went; the rest is this movement too.
- Another: the end of a conversation that an agent writes (`app/src/line_stays.rs::Lines::follow`), as in T3
  Code. Who reads at the end sees the new words in the first frame, whole, under those that stand where
  they were, and all of it goes up to the new end: nine tenths of the way in an eighth of a
  second. What comes meanwhile only moves that end, and it goes on from where it is, as fast as it was. But
  what comes less than 0.8 s after the one before is there at once, for every drawing of it costs as much as
  one of a scroll: a fast answer lands, block by block. The same for a block of code, a table, the steps of the
  work and the end of the turn, in a second pane, a side chat and a thread of another machine. Under a button
  that is held nothing moves (one selects words), and it goes on when it is let go. It is there at once with
  reduced motion, where no graphics chip draws (the processor would draw each frame), in a window that one does
  not work in, while the connection is cut or the thread is read anew, and in a conversation that opens. Who has
  scrolled up stands still; who turns the wheel down on the way goes on to the end.
- Never moves: a list that is loaded, that comes whole again, or that is another server's; streamed words
  by themselves, which do not fade or slide in; anything while the person drags. Nor does a list glide to a row it is sent to
  (`list::Rows::jumps`): it is there, and only what changed its place among the others glides.
- Words that say something loads come after 150 ms and go at once (`wait.rs`): most of it is there before, and
  words for a few pictures only flicker. Done in the side panel: changes, files, a file, an attachment, a side chat.
- A menu floats. It never pushes what is under it. A notice that needs room in a list takes it, and
  gives it back, only while the pointer is not at work in that list (`app/low_limits.rs::Room`): not on it,
  or still for 5 s without a wheel (a press that is held counts too, for 30 s at most), or a key was pressed since, or
  the window is left. The list
  takes no press of the pointer right after it (`shift_guard::Guard::foot`). Two at the foot of the thread list do
  not follow this yet and still move it: the news of an update (`updates_view::sidebar`) and a machine that is
  lost (`environments::lost`).
- What approves, sends, stops or deletes takes no press while it moves, and never comes under the
  pointer by a movement that somebody else caused. A row that leaves takes no press, key or focus.
- A row that would cross the others fades out where it was and in where it lands.
- "Reduce motion" is the system's, and is followed: things are there at once, or fade.
- A part at rest asks for no frame: a movement ends, and the asking with it. A window that is
  covered or hidden draws nothing.
- What repeats (a spinner, the sign of a thread that works) draws only its own small place, never the
  row, the list or the window it is in.

## What comes with the pointer

- It never lies over words. It has a place of its own that is free without the pointer (the cross of
  a limit's warning), or it takes the place of something small that is then gone (`list::over` in the
  place of `list::under`: a thread's age, a count), or the line is drawn a second time with the
  buttons in it, so that a long name ends before them (`list::either`).
- What is `under` needs to hear of the pointer from the row. An element with a `hover_fill` hears for
  itself only: in a row with a button beside it, its ground is a `group_fill`.
- Over a picture or a page it may lie: there is no place beside it.
- `crates/app/tests/it/over_words.rs` brings up everything of this sort in every scene and is red
  when its box meets one of words. What takes a place or lies over a picture is named there.

## Buttons

The app had 484 buttons made by hand (`.role("button")`) and 310 of the kit's on 25 December 2026.
Those made by hand come down to five forms:

| form | how many | the part |
|---|---|---|
| an icon alone, a square of 16 to 32 | 174 | `IconButton`, `Ghost` |
| words, often with an icon or an arrow; a ground under the pointer | 98 | `Button`, `Ghost` or `GhostMuted` |
| words with a line around them, or on a ground | 34 | `Button`, `Outline` or `Secondary` |
| words alone, without room around them | 39 | `Link` |
| a whole row, a card, a heading or a picture that is pressed | 139 | no button: a later part |

The kit's are `Default` (its `Contrast` and `Submit`), `Secondary` (`Neutral`), `Outline`, `Ghost`,
`Warning`, and `Destructive` or `DestructiveOutline` (`Danger`).

- They are moved area by area; the small ones of the settings, of the sidebar and its lists, of the thread and its cards, of the composer, of pull requests and of the side panels are done,
  `scripts/by-hand --sum` says how many by hand are left in all.
  The app makes none of the kit's itself any more, and `crates/app/tests/it/parts_only.rs` is red
  when one comes back (`From<ButtonVariant>` is for the places that still name its kinds).
  `crates/app/tests/it/buttons_by_hand.txt` has the most each file may have; a test is red when
  one has more, never when it has fewer. `scripts/by-hand` lowers the numbers to what is
  there: run it when an area has moved over. A whole row or card that is pressed has no part yet:
  for one of those the number is raised by hand.
- In settings, dialogs and cards a button with words is `Size::Compact`, 28 high with words of 13, as its
  neighbours are. `Size::Micro`, with words of 11, is for a button inside a line of small text and for a
  toolbar. `by_hand.txt` counts it as `small`. At the end of a title, as "Stop" beside the name of a
  workflow's run, it reaches over its line above and below (`beside_title`), so that nothing moves
  when it goes.
- `Size::Xs`, 24 high with words of 13, is only for a dense line and a toolbar whose neighbours are not
  higher: a row of a list, the head line of a comment or of a file, a strip over the message field. Beside
  a `Compact` one, on a card, in a form or a dialog it looks like a mistake. `by_hand.txt` counts it as
  `between` and says why it stays.
- What can be done with a row of the settings, or with a whole group beside its heading, is
  `group::row_action`: `Secondary` and `Compact` on every page, in red words where it takes something away
  at once. Black is only for the main button of a dialog or a form and for the answer to a question
  ("Approve" beside "Deny"). A sign alone is for editing and deleting beside a switch. `by_hand.txt` counts
  every other look in the files of the settings as `row`.
- The boxes and colours are measured on refurnish's button in a browser, not read:
  `tests/web/buttons.json`, by `tools/parts-video/web-buttons.mjs`. Which of two classes wins is
  seen only there: at desktop width an icon is 16 also where its size names another.
- The web app gives many an icon a size of its own at the place; `icon_size` is for those.
- At work (`loading`) a button keeps its size, its place and the keyboard: what turns takes the place
  of its icon, or of the words where it has none. `turning` is for one that gives up what goes on
  ("Skip cleanup"): it looks the same, not dimmed, and is still pressed.
- `busy` is the same for one whose words say what goes on ("Saving…"): dimmed, read aloud as busy, and
  nothing turns. Both win over `disabled`, which takes the keyboard away and so is never for what the
  button's own press began; a source rule (`busy_buttons.rs`) looks for that.
- `icon_color` is for an icon whose colour says something, as the red one that stops a recording.
- `Link` is the web app's `InlineButton`: no room, no ground, a line under the words while the pointer
  is there, all at once. It takes the font of the words around it. `ink` and `icon_color` are for a sign
  whose colours are a state, as a pull request's number in a row of the list.
- In a conversation, a viewer and the side panel the app's `pressed_words` has the two looks of a small
  word that is pressed: `act` is a grey `Compact`, for what does something where it stands ("Show more",
  "Try again", "Retry"), `place` a `Link` in the blue of every link, only for what leads to another place
  ("Open chat", "Open diff"). Words in a toolbar and on a whole line that is pressed stay as they are.
- A button on a row that has the tab's or the row's own stop of the keyboard says `.focusable(false)`
  after `build`: the part is one otherwise.
- Still by hand on purpose, beside whole rows and cards: what a thread's row shows under the pointer
  (Snooze, Settle, Unpin, Discard draft), which on the web is a kind of its own without a ground; signs
  that change into another one or pulse; "Undo" at the sidebar's foot, whose word gives way to its icon;
  the project filter, which shows the projects' own icons; the heads of code blocks and
  the signs of the players, which are drawn where only some colours are at hand and not the whole `Paint`; the
  lines that fold work open; what stands on a picture; the grip and the marks beside a thread;
  the round button that sends, which each style draws its own way, and "Resume thread" in its place;
  "Compact first", which stays pressed; the line of the pill over the message field; the microphone, whose sign is a clock of
  what goes on; "Cite" and "Ask in side chat", which float over the words that are selected; what lies
  on a dark ground over a picture or a page; switches of words (`Aa`, `.*`, the drawing tools), which
  are a choice; the reviewers' button of a pull request, whose words wrap.
- A `help` that is set after `build` is read aloud too, but not where it begins with the name or is a
  part of it. Give the button its own (`.help()` before `build`) where that must be said.
- `Outline` is the app's own and not refurnish's, which fills it.

## Badges and keys

- A badge is not pressed, and its colour says nothing alone: the words name the state too.
- Its muted words are a third of the way to the usual ones, since they stand on grey, as the web app does it.
- A label from outside may have any colour. Its words are the usual ones with some of that colour, so that they
  can be read on both grounds. In a dark window the web app's share leaves the darkest ones about 4 to 1 on the
  page (black 4.0) and less on a raised ground, where usual words have more; it is kept as it is there.
- Words that are short for more get `help` before `build`: the pointer shows it, and a screen reader says it
  instead of them.
- Only a label is cut, at 160 points or where there is less room, with or without a colour; the pointer then
  shows its whole name.
- `Keys::new` takes a cap for each key, as `shortcuts::page::caps` writes them, or a whole binding for one cap.
  A screen reader hears one name for them all, with the signs of a Mac as words, and not the caps again.
- Boxes and colours are measured: `tests/web/badges.json`, by `tools/parts-video/web-badges.mjs`.

## One of a few, several of a few

`Segmented` (one is on), `Chips` (several can be) and `ChoiceCard` (one with a picture or a sentence).

- What each is to who hears the screen, and what the keys do, is `rune-headless`'s: radios in their group
  or checkboxes, one stop for Tab, then the arrows, Home and End. As in the web app the arrows choose
  among cards (`no_focus_follows()` stops that), and among segments and chips they only go, and Space
  and Enter choose. `arrows_choose()` is for segments whose choice only shows something: an arrow
  passes over all that lie between.
- Boxes and colours are measured: `tests/web/choices.json`, by `tools/parts-video/web-choices.mjs`. The
  box is the web app's; the grounds are refurnish's, which are flat. The words are 13, not its 14.
- `sign` puts a sign in the place of the words, which are its name and its tooltip then. `label` gives a
  longer name to one whose words are enough only to the eye ("Source").
- `snug()` is for a bar whose own words need the room, as the head of a file with its name.
- Without room they go on to a next line, and longer words wrap; nothing is cut.
- One that cannot be chosen says why (`unavailable`) and is still reached by the keyboard, and so are
  segments that are all switched off for the moment (`Segmented::disabled`): the keyboard is not lost.
- `two_across` puts cards with short names two beside each other, each as wide as the others, `CHOICE_APART` apart
  as all of them are.
- One that is chosen by its looks, as light or dark, has a large picture over its name: `above`, and the cards in
  `pictures`, which makes them equally wide (`picture_inside` is the room for the picture). Its tick lies on the
  picture, in a disc, so that the end of the line with the name is free. Where a choice draws the whole app anew,
  the arrows only go.
- A card that holds buttons of its own, or can be chosen in part (a theme: for light, for dark or for both), is no
  radio but a button that is on. `framed` gives it the same line, ground and tick.
- The chosen card has the stronger of the two grounds, as a chip has, and one under the pointer the weaker. `dimmed`
  is for what has to be set up first, not for a question that is asked again by the press.
- A card or a group of the settings (`Group`, below)? A choice card *is* one answer: it is pressed as a whole, has
  a tick, and stands apart from the next one. A group *holds* settings that have nothing to do with each other:
  its one card is not pressed, a line is between its rows, and what is pressed stands in a row. One question with a
  few answers that need a picture or a sentence takes choice cards, in a dialog mostly, or on a page with a large
  picture each; several settings on a page take a group, and a choice among them is a select or `Segmented` in its
  row.
- The kit's `SegmentedControl` is used nowhere any more. Radios by hand are left in some files: the numbers of
  `choice` in `crates/app/tests/it/by_hand.txt`.

## One of many signs

`Picks` is a list of icons, emoji or colours to choose one from: the icon of a project, of a group and of an
action, and the colours of a drawing.

- Each is a `Pick` with a face and a name; the name is read aloud, and is its tooltip. `Picks::named` shows it
  under the face instead, for a few that the eye does not know.
- All are one group of radios, over several headings too (`part`). Tab comes in once, at the chosen one. Left
  and Right go on, Up and Down go to the one above or below, Home and End to the first and last. Space and
  Enter choose, going there does not.
  At the edges the arrows stop: nobody goes from the first of a hundred to the last by one too many.
- The chosen one has a frame in the colour of the words, and a ground where it is a cell.
- `room` says how wide the place is: eight stand in a row at the most, fewer in a narrow window. Colours that
  need a second row share them equally.
- In the web app each is a button and a Tab of its own, which makes a hundred stops. What is where comes from
  `ProjectIconPickerDialog.tsx`.

## Menus and selects

`menu.rs` is the panel with its rows, `select.rs` the button that shows what is chosen; the list
under it is a `menu` of choices. The app had 93 of the four signs of a menu made by hand (the roles of a list and
of its rows) in 35 files on 31 December 2026, and no two areas agreed:

| | by hand | the part |
|---|---|---|
| height of a row | 28, 30, or what its words and room made of it | 28 |
| corners, panel and row | 10 or 12, 6 or 7 | 12 and 8 |
| words | 12 at weight 500, or 13 at 400 | 13 at 400 |
| what is chosen | a tick at the end or at the start, a ground, a strip, a sign of its own | one of several: a ground. On or off by itself: a tick at the start |
| the keys | arrows in some, nothing in others | the arrows round, Home, End, first letters, Return, Space |
| the mark | one of the pointer and another of the keys | one for both |
| headings, lines between groups | 22 or 24 high; in few | 28 high; `heading`, `separator` |
| what takes something away | red in one place | `destroys` |
| what is switched off | a reason in one place | `off` asks for the reason |
| the keys that do the same | in one place | `keys` |

- The numbers and colours are measured on refurnish's menu and select in a browser: `tests/web/menus.json`, by
  `tools/parts-video/web-menus.mjs`. Different on purpose: the panel is not of glass, as every
  popover here, and a select's ring is that of the other parts.
- It is there at once and gone at once, as in the web app.
- The place says what a press does, what closes the menu and where the keyboard goes then: in the app
  `Left::closes_to`, which gives it back to what opened the menu.
- A press beside an open list, or a second one on its button, lands on the layer under the list.
  `popover::scrim_back` closes and leaves the keyboard on the button; the app's `floats::scrim` is that,
  for the lists not yet moved here too. `popover::scrim` only closes: for the lists of the message
  field, which has the keyboard after them.
- The chosen row is in sight as the menu opens, and the keys begin at it; without one they begin at the
  first row that is not off, and after Up at the last. A row that is off is reached by the arrows, so
  that its reason is heard, and does nothing.
- In the app `Left::opens_menu` makes the button: Down and Up open it too. `left::and_back` is for a row
  that closes its menu: after a choice, by the keys or by the pointer, the keyboard is back on the button, and not
  on what stands next to the row that went. `Opener` says where that stands: in a pane, on the thread's card, over the window.
- `select::holds` puts a sign before a select's words and something after them, as the "default" of a branch.
  `popover::as_wide_as` makes its list as wide as the button.
- A row can have a second line, an icon with a colour of its own, or anything else before its words
  (`second`, `icon_in`, `before`). Words that are cut stand whole under the pointer. A right press has
  its menu at a point: `At::point`.
- A list that does not float but lies in a card, as the Git actions, is `inside`: the same rows and keys
  without the panel. `note` is a line that only says something, as while the rows are on their way.
  `leads` puts an arrow at the end of a row whose list takes this one's place. A row may stand in a
  `row()` with something beside it, as a link: the keys go to both.
- Rows may come, go and change while the menu is open, and the keyboard stays on its row. Rune holds it
  by the path of what has it: never put a box round a row for what the row is just now. Where that row
  goes, the keyboard rests in the menu on no row, so that a Return on its way presses nothing, and the
  arrows begin anew. Give a row the same key for as long as it does the same.
  A screen reader says "Menu" there; the places where the keys begin only hand the keyboard on, and it
  never meets them.
- A row that opens a dialog uses `and_back` too: the dialog takes the keyboard from the button and gives it
  back there.
- A menu that takes the keyboard as it opens asks for it in the press, by the app's
  `opened::menu_opened`: a row shows its mark, and takes Return and Space, only when keys brought the
  keyboard there, and later nobody knows that any more.
- Not for a list with a search field: the mark takes the keyboard, which the field has to keep. That is
  `searched`, below. A second menu beside the first has no part yet.
- `crates/app/tests/it/menus_by_hand.txt` has the most each file may have, as for the buttons, and
  `scripts/by-hand <the files you changed>` lowers it. The menus of a right press, and those of a "…", are rune-kit's
  and are not counted. `menu::metrics` gives them the values from here, once, in the app's `look.rs`:
  ground, line, corners, shadow, rooms and icons. What stays the kit's: a tick or a dot stands at the end of a row.

## Lists with a search field

`searched::Searched` is a list that hangs on a button, with a field over its rows. Its numbers and colours are
measured on the web app's in a browser: `tests/web/searched.json`, by `tools/parts-video/web-searched.mjs`.

- **An open one is always known.** The state of the app has to be `searched::Hears`, or it does not
  compile. The list tells it when it is there and when it is gone, wherever it is drawn, also in a row that
  is made after the window around it. In the app that is `App::open_lists`, which `front::seen` asks. So
  no place has to be named for the keys that wait while a list is open (`WAITS_FOR_LISTS`). What tells it
  is `told`, which speaks to the window: the app gives it no machine and no pane (`pane_view::own_in`), or a
  list whose page goes with one would be counted until a restart. A card made by hand puts it in too.
- It is a list and no dialog: the recent threads open over it, as in the web app. Never put `modal` on one,
  nor the role `dialog`: the app would hold every key back.
- The field has the keyboard as the list appears and keeps it. Up and Down move the mark round the rows
  past those that are off, a pointer that moves takes it along, Return takes the marked row, Escape
  closes. Home, End and the other arrows are the field's. The mark is at the chosen row, and after
  something is typed at the first that fits. With nothing marked Return does nothing; the web app's closes.
- Tab closes it and goes on from the button, and Shift+Tab stops at the button, as in the web app: what
  floats comes after all else in the window, so the next place would be somewhere else. `goes_on` does it, and
  `Left::closes_to` with `Opener::Window` for a menu without a field.
- It goes to the other side of its button where there is no room, and stays on that side until it is closed,
  as the web app's (`lazyFlip`): fewer rows after a letter would fit again, and the field would jump over the
  button while one types. Rune tells the side (`memo::anchor_placement`), but also that of the list that was
  open before, so `Search::stands` says whether this one was drawn yet. A place has to drop its `Search` when
  the list closes, which it does for what was typed anyway.
- What fits is asked anew with each key, not taken from what was last drawn: Return right after the last
  letter takes the row that fits all of them.
- A row is a menu's `Row` in a `Choice` with an id. It is found by its words, those under them, and what
  `also` adds. `fits` says how, and the web app's lists differ in that: take the rule of the list's own code there
  from `talia_native_client::find::lists`, whose answers are recorded from the web app's. `apart` is for a list
  that asks each of the three by itself: "v2 eleven" then does not find "Flash v2" with the id "eleven_flash_v2".
- Only the rows in sight are made, as the window is laid out: with 1,000 rows a letter is there in a few
  milliseconds. So a page's handlers do not get their machine with the page: say
  `.owned(move |row| own_machine(&server, row))`, unless what the list does names the server itself.
- The place keeps the `Search`, drops it in `on_close` and gives the keyboard back to the button there.
  `build` gives what closes the list on a press beside it, and the list: both go into the window's layer.
  In the app it says `Left::closes_when_left` too, for Tab.
- Where nothing else says whether the list is open, the `Search` does: `under` takes the button, opens and
  closes the list with it, and gives the keyboard back. In the app that is `floats::searched`.
- Where several rows can be on, they are `Row::check`s and the list `stays`: a taken row leaves it open, with what is
  typed and the mark. A row over them all ("All languages") is `unsearched`: it goes while something is typed.
- Where Shift adds a row to those that are on, or takes it out, `on_more` hears it, by a press and by Return. A press
  without Shift takes that row alone and closes the list: the project filter. `begins` says at which row the mark is then.
- A row can have buttons and signs at its end (`Row::end`), some of them only while it is marked or the pointer or the
  keyboard is in it (`end_over`). Say `tab_inside`: Tab goes from the field to them, and from the last one on from the
  button that opened the list. What a sign means is `heard`. Where the button with the keyboard goes, and no other is
  there, the field has it again. A `Row::check` that is `ticked` keeps the room of its tick, so no button moves under
  the pointer as it is turned on.
- Where a server finds the rows, `on_typed` is the moment to ask it: the `Search` has what is typed. Until the answer the
  list shows what fits of the rows it has, and the place says with `said` or `none` that more are on their way.
- `columns` are names over the rows, for what stands at their end: "Remote" over the switches of a diff's base.
- `foot` stands under the rows and does not scroll with them, as the filter by machine. Its rows are `Row::alone`.
- `means` is for lists that know a row by another name than its words, as "ts": that row is the first then.
- `back_to` is for a list about a text, which gets the keyboard back in place of the button.
- The field is called what its `hint` says. Where that has dots or is a question, give it a name: `named`.
- `wide` sets its width. Without it the list is as wide as its button, and has the least width of a menu: its rows are
  not known beforehand, and a field without any width cannot have the keyboard.
- A path under a row's words is `cut`: one line, and all of it under the pointer. In a row of one line `cut` is for what
  stands at the end (`detail`), as the branch that a new one comes from.
- For few rows the web app has a menu without a field: take `menu::menu`.

## Dialogs

The app had 78 cards with the role of a dialog or a question made by hand on 31 December 2026, in
these forms:

| form | what differed among them | the part |
|---|---|---|
| a question over the window, 19 | 420 to 640 wide, a room of 20, a gap of 6 to 12, most without a highest height, so that a very low window cut their buttons | `Question` |
| a dialog over the window, 30 | 400 to 768 wide, a room of 12 to 24, a cross in few, some scroll whole and some only their body, a press beside closes some | `Dialog` |
| a question in its page, 9 | not over anything: a card among the settings | none: they stay in the page |
| a list to search in, 4 (`Command`, below); what hangs on a button, 8; the whole window or a page's own, 8 | | later parts, no dialog |

- `crates/app/tests/it/by_hand.txt` (`dialog`) has the most each file may have; `scripts/by-hand`
  lowers the numbers, and `--sum` says what is left. It follows by area.
- In the app some 25 forms are drawn by `over_window` and its two sisters (`sign_in_view.rs`), which
  is a `Dialog` whose body the caller fills with its own heading and buttons: they scroll with it. A
  question before something is done is `asks_over_window`. A new dialog takes the part itself.
- The caller keeps its keys, words and order. `over` is the key of the ground, `key` that of the card.
- `dialog::open()` says how many are open over the window. The app puts the messages that stood there
  aside by it, so that none hides a question; those that come meanwhile are over it.
- Questions about what the settings show are `sign_in_view::asks` with `takes_away` for the act.
- What says no has the keyboard first: in a `Dialog` with an `Act` the first of `foot`, else the
  cross, unless the body has what says `autofocus`. That does nothing on a field the kit builds, which
  is a frame: a dialog with an act that is there to be filled in says `begins_in_body`. One that is only
  read says `begins_at_cross`, where the first button of its foot does more than close it. A press of
  the pointer never gives an act the keyboard, heard or not: the next space somebody types would press
  it.
- A screen reader hears the words under the heading with it, in a dialog too.
- What deletes or approves is an `Act`, in a `Dialog` too. What it hears, from the press that opened the card, moved the button, made it another one, or was heard:

  | | heard after |
  |---|---|
  | a mouse that moves on the button | 200 ms, when the card is open |
  | a mouse at rest there, a finger | 500 ms (the system's double click, at most 1 s) |
  | a key, what reads the screen aloud | at once |

  The web hears all at once. A press that is not heard dims the button for a moment and is never done
  later. `tests/dialog.rs` measures it.
- In the app an act is made with `keys::act`: nor does it hear the second of two quick presses at one
  place (700 ms, or the system's double click where that is longer). So who pressed too early with a
  mouse on the move is heard on the next press, and a mouse at rest or a finger that long after the
  early one. A place needs no clock of its own for that; one that has it all the same gives it to
  `keys::act_once`, so that a press it does not take is answered and counts for nothing.
  `keys::act_after` asks that clock for a key too: for what lets a machine in or uses up a credit.
- **A card that comes by itself** (a server answered, a time was over) says `by_itself(true)`: for
  700 ms neither what says no nor an act, no key and no Escape is heard, whatever the hand does, and as
  long as somebody writes on. Who pressed in that time, with a mouse on the move too, is heard again
  only that long after it. Buttons in `body` and `left` are the caller's and are not held: such a card
  has none there that matters. Today: "Delete the worktree too?", "Quit and lose changes?",
  "Use a reset credit?" where the page had to wait for its figures,
  "Trust this SSH host?", and a project's worktree commands.
  For a card that stands at the side and is no dialog, `Act::aside` gives the button with that guard.
- **Begins at its act:** `Question::begins_at_act` gives the keyboard to the last act, as the web does
  before an update (`initialFocus: "confirm"`), so that Return goes on with what was just asked for. It
  stays at "Cancel" where the act deletes, cannot be pressed, or the card came by itself. Today: the two
  questions before an update.
- The key of an act is the only one of that name in the window: its guard is kept by it.
- `Question`: `no` does what Escape does, unless `declines` says otherwise. Both have `body`, `error`
  (red, under the body) and `left` (at the other end of the foot); `Act::busy` turns something in the
  act and holds the others, but not "Cancel" and Escape: the caller says whether they stop the work,
  leave it going on behind, or do nothing until it is over (then `Question::held`, which dims
  "Cancel"). An error comes into sight where the window is low. `Dialog::plain` is a body with its own
  room and scrolling. Page Up and Page Down move the innermost around the keyboard that goes on that
  way: a list in a form first, then the form.
  `Dialog::untitled` says the title and does not draw it. `sign` is a small picture before the
  heading, in the middle of its first line.
- The body and the foot have keys of their own, so that words or an error that come while it is open
  move nothing in the tree: a field keeps the caret, a button the press under way.
- `shows_bar` (`Question`, `Dialog`) puts a bar beside what scrolls for as long as not all of it fits.
  For what one yes agrees to unread otherwise, as several commands: they are counted over the first
  too.
- **The line over the foot:** a question has it, and so has a dialog with an `Act`. A form or a wizard
  has none: it says `bare()`, as `variant="bare"` in the web app. Without the line something else has
  to show in a low window that more is below: the body fades out at the buttons, and a bar stands
  beside it, as a fade is not seen where a row ends just there. `body` does both by itself. A `plain`
  body makes what scrolls with `dialog::scrolls`, with `DIALOG_BARE_UNDER` under its last piece.
- What scrolls fades where it goes on. A dialog keeps its heading; that of a question scrolls with its
  words, as it can be the name of a thread.
- A press beside a dialog closes it only where `closes_outside` says so: not where something typed
  would be lost: `closes_outside(name.is_empty())`. Ask what the fields say now, no mark that something
  was typed once: it never goes back, or comes too late. A question never.
- `close` gives the keyboard back to what had it by itself. A "Cancel" that puts it elsewhere, as into
  the message field, is the caller's own (`foot`, or `declines` of a question), and a cross that does
  as "Cancel" says `cross_does`.
- The boxes are measured on refurnish's own in a browser: `tests/web/dialog.json`, by
  `tools/parts-video/web-dialog.mjs`. On purpose other than there: a narrow window keeps the card in
  the middle with its buttons in a row (the web's sheet puts what deletes over "Cancel", as wide as
  the window). The ground is the kit's `scrim`, which `look.rs` sets: `SCRIM`, and `SCRIM_DARK` in a
  dark window and under black chrome.

## Dialogs to search in

`command::Command` is the web app's command dialog: a field, the rows under it and a foot with the keys. The picker
of a thread for an issue or a pull request, "Go to file" and the search in files are made of it; the palette,
"Add project" and the recent threads still are made by hand. Its boxes and colours are measured in a browser:
`tests/web/command.json`, by `tools/parts-video/web-command.mjs`.

- It is for what hangs on no button. A list under a button is `searched::Searched`.
- The place has the state: what is typed, the rows, which one is marked, and the keys (`on_key_preview` of the
  field). The part does not filter: the file dialogs ask the server.
- Say the marked row twice: `Row::marked`, and `active_descendant` of the field, which a screen reader reads.
  A pointer marks a row when it moves (`on_pointer_move_local`), not when a list comes up under it.
- `command::held` goes round the built field, with the key of the list.
- A row's press comes before its `role("option")`: what takes a press is a button by itself.
- `list` takes finished rows, all of them each time something changes. Where there can be many, as 500 threads, take
  `rows`, which makes those near what is in sight: the keys go to a row with `scroll_into_view_in`, and the row says
  its `position_in_set`.
- `tall` is for one that lists nothing before something is typed: its height stays.
- It stands at a quarter of the window's height and is 420 high at most, as the web app's. In a narrow window the web
  app puts it at the upper edge, for a phone's keyboard; here it stands as in a wide one. It comes and goes without a
  movement, where the web app's takes 200 ms: one types into it right after the keys that open it.
- Two of its dialogs are not wholly this on the web. The picker of a thread is a plain dialog in the middle of the
  window there, with only the field and the rows of this. The search in all files has rows 28 high there; here they are
  32, as every row of this.

## A group of the settings

`Group`: a heading, words under it, what is done with the whole group at its right, and a card (`group::card`)
with rows and a line between two. The heading and the words begin where the card begins.

- The numbers are the web app's (`settings/settingsLayout.tsx`), read by `part-values`: 16 at weight 600, muted;
  4 to the words, 8 to the card, 28 between two groups (`GROUP_APART`); a row has 16 at the sides and 12 over
  and under.
- In the app `settings_page::group` makes it with the card that the setting "Style" dresses, and
  `settings_page::heading` is the heading alone, for the pages not yet moved: they look the same, but keep their own
  distances. Those are Environments and what it lists (`access_view.rs`, `access_extras_view.rs`,
  `connect_view.rs`, `connect_requests_view.rs`, `environments_page.rs`, `ssh_many_view.rs`), Tools
  (`tools_view.rs`), Scheduled tasks, Diagnostics, the layout editor, and the lower groups of a project's page.
- What is optional is added so that the heading's buttons and the card keep their places in the tree.
- On these pages a select has a line around it: `select::outlined`, or `settings_page::outlined` around one of
  rune-kit's, whose list has not moved to `menu` yet. Without a line only in the message field and in toolbars.

## The steps of a window

`steps::steps` with a `steps::Step` each: the web app's `WizardSteps` (`ui/wizard.tsx`). A circle with the number or
a tick, the name, and a line around the present one. In the app `Look::steps` gives it the colours.

- Boxes and colours are measured: `tests/web/steps.json`, by `tools/parts-video/web-steps.mjs`.
- On purpose other than there: in a narrow window the web app hides the names, and only circles are left. Here they
  stay, and without room a step goes on to a next line. And it is read aloud as "Identity, step 2 of 3", where the
  web app says "Identity, step 2".
- What was chosen in a step that is done (`chosen`) is read aloud and not shown, as there.
- `disabled` for one that cannot be gone to yet, which the keyboard passes over; `unavailable` while something is
  saved, where the keyboard stays.
- A step keeps its key when another becomes the present one, so that the keyboard stays on it.

## Where there is nothing

`empty.rs`, in two forms. A `notice` is for a list that was narrowed to nothing or cannot be read: a sign, a
title, words, and the buttons that change the answer. A `page` is for one that has nothing yet: the ghost of its rows, which
no screen reader hears, and tiles that say how something gets there. Lists of issues and of pull requests have it; the pages
of workflows, usage and the browser still have their own.

- Its buttons are `Secondary`, 28 high, and `Ghost` for "Check again"; in a tile 24 high. On the web the ones in a
  tile are ghosts too. Here they have a ground, since no line says where they end.
- The web app puts the tiles one below the other by the window's width, here it is the list's: a list can be
  narrow in a wide window.
- A tile has the ground and the line of a card of the settings, where the web app has only its ground.

## Changing something here

**A new value.** A line in the list of its part, `native/scripts/part_values/<part>.py`, then run
`native/scripts/part-values`. One that is made from another says so: `less("CARD")`, or
`on("CARD", lambda one, card: ...)`. What a value and a list are: the head of that script.

**A new part.**

1. One file with its sizes, its states and its movement. It takes a `Paint` and gives back an `El`;
   the caller sets its key, its name and what a press does.
2. A test on the manual clock (`tests/moves.rs`): what is seen at the start, in the middle, at the end; and
   that no frame is asked for after it, nor in a covered window.
3. Its values, if it has its own: a new file `part_values/<part>.py`, and run the script.
4. Its file in the gallery: see below.
5. The same change recorded here and in the web app, side by side. Red from one frame (17 ms), one
   point, or a tenth of opacity.
6. Somebody other than its builder looks at the frames and writes down what they saw.

**A new picture.** In the part's file of the gallery, `src/bin/gallery/<part>.rs`. A new file there has two lines in
`states.rs`, `mod` and `PARTS` (two, since `cargo fmt` passes over a file whose `mod` a macro writes). Every state
has one: at rest, under the pointer, pressed, with the keyboard, chosen, switched off, loading, open; light and
dark; long words; narrow. CI does not compile the gallery; this does, in `native/`:

    ../scripts/heavy cargo clippy --locked -p talia-native-parts --features tooling --all-targets -- -D warnings

**A list is red** (`crates/app/tests/it/*by_hand.txt`): a file has more by hand than before. Take the part or the value
that the test names. Only where there is none, the number is raised by hand, with the reason in the pull request.
What became less is lowered by `native/scripts/by-hand <the files you changed>`.

**A file gets another name, or is split.** Its line with the name in those lists gets the new name, and a part that
was split off a name of its own, with its share of the numbers.

**Two changes meet.** Git puts two changes together where neither touches the other's lines, or a line beside them.
So what each change would have to write anew is written nowhere: no totals in a document (`by-hand --sum` prints
them), no checksum over a file, and in the lists a name between the numbers of two files. Where they meet:

- In a list of values (`part_values/*.py`), as when both add one at its end: **keep both sides**, unless it is the same
  value. Taking one side loses the other's value, and nothing is red.
- In what is written (`src/values.rs`, `src/values/`): take either side, then run `native/scripts/part-values`. Do that too
  when the check is red although git found no conflict: one changed what the other's value is made from.
- In the two lists of `states.rs`, as with two new parts beside each other in the alphabet: keep both, in order.
- In a list of what is by hand: take either side, or both, then run `native/scripts/by-hand <those files>`. Is the test
  red then, the higher number was right.

## Approved pictures

`pictures/` has each part in each state, and each change at its start, middle and end, as CI's Linux
machine draws it. `pictures.mjs` is red when a picture looks otherwise, or a part asks for a frame at
rest. No CI job runs it yet, so run it before a pull request that touches a part. A
look that changed on purpose brings its new pictures in the same commit; the lead who merges opens
them and says so. How: `tools/parts-video/README.md`.
