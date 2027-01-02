# The native app's conversation, as built

What `native/` does with a thread. The layout of the workspace is in
[`../native.md`](../native.md).

## What exists

| Part | The web app (commit `6deba9ac`) | Here |
| --- | --- | --- |
| Output of an open row | `orchestration.subscribeCommandOutput` for commands, `getTurnItem` for tools and edits | `client/src/output.rs`, `client/details.rs`, `app/src/printed.rs` |
| Approvals | in the pill over the message field, or on a card where there is none; Return and Escape, a message that declines | `client/src/requests.rs`, `app/src/approval.rs` |
| Questions | one at a time in the pill over the message field, with a field of its own for free text; digits pick (the choices say "Alt+1" or "⌥1" while that field has the keyboard) | `client/src/requests.rs`, `app/src/ask.rs` |
| "Paused at" | while a thread waits for an answer | `client/src/timeline.rs` |
| Sending | the access mode first, pictures stored with `assets.persistChatAttachments`, then `message.dispatch` with the model | `client/src/send.rs` |
| Steer, queue | Return steers, Ctrl or ⌘ with Return queues; a queued message is removed or sent now | `app/src/composer.rs`, `field.rs` |
| Resume thread | the button beside an empty field, and Return in it, after a stop, a failure or with a held queue; not in the side chat's field | `client/src/thread/continuation.rs`, `app/src/app/continuation.rs` |
| "vs main" | `review.getDiffPreview` when the status changes, else the status' counts | `client/src/vcs.rs` |
| Project actions | the settings' list (`resolveProjectScripts`), saved with `server.updateSettings`; `t3.json` offers; run with `terminal.open`, `write`, `attach` | `client/src/places/actions.rs`, `client/run.rs`, `app/src/actions.rs` |
| Under an answer and a table | copy, and the time | `app/src/rows.rs`, `tables.rs` |
| A code block | its file or language, with the icon of either, a wrap switch, "Run in terminal" for one line of a shell (typed only if connection, thread and server stay as at the press; else the terminal says it was not run), copy | `client/src/code_blocks.rs`, `app/src/code_blocks_view.rs` |
| A ```` ```diff ```` block | the same head, its lines in the colours of added and removed | `app/src/code_blocks_view.rs` |
| File icons | Pierre's and the web app's own, written from upstream's sources (`tests/upstream/file_icons.mjs`, licences in `app/src/file_icons/NOTICE.md`) | `client/src/file_icons.rs`, `app/src/file_icons.rs` |
| "Word wrap" | on the Appearance page, kept on this device; code blocks and the diff panel start by it | `client/src/settings.rs` |
| A table's button | a menu: Markdown, CSV, HTML, text for chat apps, written as the web writes them (`tests/upstream/tables.mjs`), and PNG (a second drawing of the table, off the window) | `client/src/code_blocks/table.rs`, `app/src/code_blocks_view.rs` |
| A Mermaid block | the diagram, a button for its code, copy, a press shows it large; its source while it arrives or if it cannot be drawn | `app/src/code_blocks_view.rs` (Rune draws it, no browser) |
| A link to a page | no underline, a globe or the GitHub mark after it | `app/src/look.rs` |
| Footnotes | superscript numbers, the notes small under a line at the end of the answer, numbered as the web's renderer does (`tests/upstream/footnotes.mjs`); no number is a link and there is no "↩" | `client/src/footnotes.rs`, `app/src/rows.rs` |
| A video or sound in an answer's words | its player where the words have it (in a paragraph or a list), also while the answer is said ("Videos and sounds") | `app/src/player_view.rs`, `app/src/media.rs` (`inline`: Rune draws an element in place of a picture, so a one-pixel picture stands for the file) |
| A picture in a message | alone in its paragraph the toolkit draws it; any other stands in its line, several without words side by side. Its room is there before it is: by the size the server sends with an answer (`mediaSizes`), or the one it had when it was last shown (`app/src/app/shapes.rs`), else 16:9. One that is gone is a box in its place, also while it is asked for again each time its row comes back | `app/src/media.rs` (`inline`, `Bare`), `app/src/media/lined.rs` |
| Model, effort, access, branch | `server.getConfig`, `vcs.listRefs`, `vcs.switchRef` | `client/src/catalog.rs`, `app/src/choose.rs` |
| `https` servers | the system's certificates and proxy, hosted pairing links | `client/src/transport.rs`, `proxy.rs`, `pairing.rs` |
| Settings, Reports | not there; talia's own: the faults in talia noted on this server, the exact public text of one, and the press that sends it (`talia-report-sender`) | `client/src/fault_reports.rs`, `app/src/fault_reports_view.rs` |
| Several servers | one list of all their threads; Settings, "Environments": switch, "Add environment", remove. The sidebar names none; a line over its foot says when one that is not on the window is not reached | `client/src/store.rs` (all that keeps a token: a file for its owner, or the Keychain in an app signed with talia's Developer ID, of which there is none yet), `app/src/environments.rs`, `app/machines.rs`, `app/keeping.rs`, `app/unwritten.rs` (what the file will say once everything that waits is written: ask that, not the file, before a decision), `app/one_list.rs` |

## What surprised

- A page of older turns leaves the reader where they were only if the list holds the first
  message in sight: never the row that loads the page, nor a heading above the oldest message
  (`rows::heads` with `El::no_scroll_anchor`, in the thread and in a linked one). Rune's
  `scroll_anchor_off_top` holds nothing at the very top, so the view stays there and asks for
  every page in turn; the lists do not use it.
- What is read in a long answer keeps its place at another width of the conversation
  (`app/src/line_stays.rs`). Not with `El::scroll_anchor`: it holds in every commit, and so against
  a fold that opens and the work that closes. Nor from `on_layout` or `on_scroll_offset_state`:
  what they ask for shows one frame late. A view that reads the layout is drawn again in the same
  commit, and what is mounted there is heard before that frame is shown. Only words of an answer or a
  sent message are held: `scroll_key_to` moves the nearest room that scrolls, and a group of steps or
  printed output is one.
- The end of a conversation glides after what the agent writes (`Lines::follow` in the same file). T3 Code does
  it with `scrollTo({ behavior: "smooth" })` while a turn works. Measured in Chromium: 56 points take 45 ms for
  half and 112 for all, 229 points 81 and 231, 800 points 131 and 414; asked again on the way it stops for two
  or three frames. Ours is a spring of 0.2 s (half in 53 ms, nine tenths in 124, whatever the way), put at its
  end for the last half point: each drawing costs the same, so a long tail is what would be dear. Rune's own
  glide takes 0.32 s. It keeps its speed when the end moves on, so it is asked once and not again until it is
  there. Rune says nothing when something else ends a glide (a finger, the keyboard that goes to a field, the
  reading aloud): a look that finds it no further after 250 ms and a drawing takes it for stopped.
  How often it may glide is bound (`APART`, `LONGEST`). Without that the answer of `bench/apps`, a block about
  every 0.55 s, took 62 % of a core where no graphics chip draws, and 10 % when it landed. Bound, it mostly lands
  there: 9 to 13 % became 10 to 15 %. An answer half as fast glides with each block: 6 to 9 % became 19 to 30 %
  without a graphics chip (about as much as T3 Code), 9 to 11 % became 14 to 15 % on a Mac. Rune draws only what changed,
  but that is the whole conversation. GitHub's Macs ask for reduced motion: nothing glides there until that is off.
  Needed for it: `release_stick_bottom` in the same drawing (else the list is pinned and lands), and a place in
  `app/news.rs` (an unprompted drawing turns a glide off). On the way `on_at_bottom` says "no": `glides_to_end` is
  asked wherever "has scrolled away" is decided.
  `grow_visible_tail` was not taken: it hides the new words behind an edge.
- That page is asked for ahead of a reader who scrolls up, further ahead the faster they go, and
  small pages are followed by up to three more (`client/src/earlier.rs`, the web's
  `threadHistoryAutoLoad.ts`). The first row in sight asks too, however it came there; after a
  failure only a press on it does.
- Rune's `on_visible_rows` speaks again only when the keys of the rows change. A page that holds
  only steps of a long finished turn, which is one line, changes none: `Main::earlier_goes_on` (and
  `linked_first_in_sight` for a linked thread) asks for the next one, and also when a connection
  comes to a thread that was opened from its copy. A turn of 400 steps of 15 KB takes three such
  pages of the server's 2 MB. `throughEntryId` would bring it in one, but of up to 8 MB within the
  same minute, and the server reads the whole thread for it, not a window.
- A conversation within 40 points of its end counts as at its end when its size changes
  (`Main::lost_end`): Rune holds the end only within half a point, and lets the rows glide to it.
  A lower message field of a line or so keeps that glide.
- A thread opens again where the reader left it (`app/reading_place.rs`, the web app's
  `useTimelinePositionRestore.ts`), else at your last message or its end, as the settings say. Kept, while
  the app runs: the first six rows in sight, for a row may be gone meanwhile; one that is folded away
  leads to the line it is under. So it is behind a new tab or a surface of its own. Pages that were
  loaded then are asked for again before it goes there; a scroll by hand, a search or a sent message ends
  that. Rune finds a row that is not mounted only by the whole path of its list (`…/timeline/rows/<row>`).
- The steps of an unfolded group scroll in a room of their own, about ten lines high (`group_box.rs`, the web
  app's `ExpandedWorkGroupEntries`); an opened step makes it higher. In `Main::rows` each step is still a row:
  only the lists put a run of them into one place, and `group_box::Places` translates between rows and places.
  How far a room was scrolled is kept while the app runs.
- The line of a step or a group tells its time only under the pointer or the keyboard, and only then does the
  time take room from the words. Rune does not lay out anew on hover, so `rows::ended` draws the line twice,
  one over the other: a test that counts words finds both. An answered approval has a line of its own
  (`approval::answered`) and tells no time yet; the web shows one there too.
- "Thinking" (`Row::Thinking`) stands under a running turn while nothing at its end moves:
  "Waiting on subagents" where those are the last of it. A failed step before it stays in sight; the
  web folds it under that line. While the user is waited for there is none; the web shows it
  beside a question. Where there is a message field the pill says it instead.
- What the server sends may hold a row newer than the app, or a `null` where
  upstream writes `undefined`. The lists of the thread list and of a
  conversation are read row by row (`client/src/wire.rs`): a row that cannot
  be read is left out, never the list. An update of one such row of the thread
  list keeps what was read of it before.
- The server leaves the output of commands and tools, and every diff of an
  edit, out of a thread. A row asks for it when it is opened and stops when it
  is closed.
- A message sent while an approval waits declines it: as the answer's feedback
  where the driver takes feedback, else a decline and then the message.
- What a person approves is all there and hides nothing (`client/src/approval_text.rs`, the
  web app's `approvalTextParts`): the command, the reason and a change's diff are kept whole,
  past 100,000 characters as their beginning and end, and each character a screen would not
  draw stands by its name. Not as in the web app: of the combining marks on one letter five are drawn and the rest
  named, since a pile of them covers the lines beside it. The worktree commands, an MCP app's question and the handoff, link
  and secret cards use the same function. Copying from the card gives the characters
  themselves (the web app copies the names). Unlike the form before, a non-breaking or wide
  space is not named. A question of the agent's is not treated so.
- The colours and carriage returns of output come from the server's own
  terminal screen, `crates/talia-thread-stream/src/command_output`, compiled
  into the client by path. A change there is a change of the app.

- Rune's own drawing of a diagram it cannot draw is the bare source, with no
  head, so the app gives it a renderer of its own. A renderer, as a `diff`
  frame, keeps Rune from caching a text, so only a text with such a block has
  one.
- A file header of one's own gets no background from rune-kit's `DiffView`,
  so the lines show through the one that stays at the top. The diff panel and
  the Code tab put theirs on `diff_panel::on_ground`.
- In a scroll area a child that only grows is as tall as its content: to put
  something in the middle of one, give the child `h_full` too.
- A queued message is not a turn item: the list comes from the runs that wait
  and their messages.
- The key that pastes a picture reads it with `arboard`, before the field reads
  the clipboard (its text, HTML and picture). On a Mac, Command-V may go to the Edit menu before the field sees
  it: nobody has tried.
- Rune lets go of all uploaded pictures while a window is covered, minimised or hidden, and its first
  frame after that has them all again (`tests/it/seen_again.rs`). An image budget (`image_gpu_budget`) would not
  keep them: it counts only what Rune loaded itself, and talia gives it decoded pixels.
- A project's icon that is shown goes only when the server says that there is none
  (an address that ends in `project-favicon-missing`, or `AssetProjectFaviconNotFoundError`); after any other failure it stays, also on disk.
- A covered window of Rune's burns a core once a late fallback font (emoji,
  CJK) has arrived: it keeps asking for a redraw that a covered window never
  makes. `native/vendor/rune-host` is Rune's crate with that condition
  repaired (and libXau's buffer, below), put in its place by `[patch]`; its README says when to delete it.
  That a covered window rests was seen on the Mac and on X. That an uncovered
  one draws at once, in the new fonts, was seen on X only: the Mac half is open.
- On Linux a start without `XAUTHORITY` could die after about 200 ms (`malloc_consolidate():
  unaligned fastbin chunk detected`, 27 of 100 in one container). The accessibility bus only
  changed the timing. libXau keeps the name `$HOME/.Xauthority` in one buffer without a lock, and
  Rune's main thread and its GPU prewarm connect to X at the same moment. `main` now puts that name
  into the environment before the first thread, and libXau uses no buffer
  (`native/vendor/rune-host/src/platform/xauthority.rs`). What the app starts inherits the variable.
- On a Mac a trackpad glide (what goes on after the fingers have left) was uneven: up to a third of the frames
  moved by nothing or by two of macOS's reports, because both come 120 times a second but not in step.
  `rune-host` now moves each frame by what belongs to its own stretch of time, 14 ms behind. The steps of a
  glide are even, the times written on them are up to 5 ms off, so the times are straightened first; used as
  they are, they make every frame shake a little, which a person felt as worse than before. While the fingers
  are on the trackpad nothing waits, and the 14 ms begin little by little, or the page would stand still for a
  frame when they leave. After a slow frame Rune leaves out a frame to be 8 ms nearer again: not in a glide. A
  wheel with notches, screens of another rhythm than 60 or 120 Hz, Linux, and menus in a window of their own are
  as they were. Checked by `tests/it/even_scroll.rs` without a window.
- On Linux with X11 and no graphics chip (a virtual machine, a remote desktop) the processor draws the window, and
  Rune waited one screen interval after each finished frame: 8 ms of work made 25 ms from frame to frame, so about
  40 a second while scrolling. `rune-host` now counts the wait from when the frame began (`next_frame_at`,
  `tests/it/frame_rhythm.rs`). Wayland says itself when a frame is due, and with a graphics chip the screen does.
- What a frame of scrolling costs: `node native/scripts/scroll-frames.mjs <build> [<other build>] --cases flick,plain,panes`
  plays the same input into one or two release builds without a window (scenes in `scroll_scenes.rs`, times written by
  `frame_costs.rs` when `TALIA_FRAMES` names a file). It says nothing of the graphics chip. With two it also says whether
  everything stands at the same place in every frame, and where it does not, whether the second scrolls as well (`judge`).
- The rule for a change to scrolling: a person must not feel or see it. What once felt bad was unevenness (above): frames that stand
  still, frames that move twice as far, a small shake in every frame. So the steps from frame to frame are as even as before
  (none more that stands still, goes back or goes twice as far, and nothing in sight goes 0.1 points further or less far in a
  frame than before, as a small shake is felt too), the list is never a device pixel (0.5 points) from where it
  was, and nothing in sight jumps, comes late or changes its height where it did not. Less than a pixel, and rows out of
  sight, may differ: which of these are laid in and measured in which frame is not felt. The exact comparison was the rule
  until #450 and kept a change out that nobody would have seen.
- The wheel events of that script come a quarter of a frame before the frame that takes them. Until #450 they lay on its edge, and
  every third frame got none and the next two: costs of a flick from before cannot be held against those since.
- While one scrolls the view is made anew when Rune needs rows that are not laid in, and when something else is to be drawn for the
  rows in sight (`Main::sees_rows`: the marks and buttons of the overview, "Jump to current"). What is newly drawn after
  `navigate.seen` has to be compared there, or it goes stale. So nothing in it goes through all rows
  of a thread or reads the server's list of keys: `Main::whole` (made with the rows) and `Main::rules` have the answers.
  A frame in which older messages are laid in makes it up to three times: twice by Rune (what the poll changed, before a wheel
  event of that frame is taken, and what that event uncovers) and once for the rows in sight, when something drawn
  from them changes (above); `navigate_refold` moves `navigate.seen` with the rows, so that the same ones change nothing. What only
  a hover card says is made for that card (`Main::lineage_row`), and what holds for a whole list (`App::own_row_layout`) is read once for it, not for each row. The
  case `page` of `scroll-frames.mjs` has such a frame.
- Earlier messages are asked for further ahead than in the web app (`client/src/earlier.rs`), a wanted difference: its
  most is 2,400 points or three windows, a third of a second at 7,200 points a second (60 notches), while the first page of
  a long thread (up to 2 MB, not compressed) takes longer behind a line or from a cold disk; the page then stood still at the top. Now
  it is the speed times one and a half of what the last page took (0.6 to 2 s, 1 s before the first), and 12,000 points at the
  most. One page at a time, only for a scroll by hand; what is loaded and not seen stays below that and one page. An answer that takes
  longer than 2 s still stops the fastest scroll. The pane of a linked machine's thread asks by the same rule.
- What was tried to make scrolling cheaper (December 2026, Linux, 95 % of the frames' times on the window's thread):
  - Kept: the keys read once (a flick 5.65 to 4.63 ms, with the next one) and what is known of all rows (counts in
    threads of thousands of turns).
  - Kept at the third try: making the view anew only when the marks at the side or "Jump to current" change. Twice it was
    dropped because rows out of sight are measured in other frames then. In sight that is 0.05 points at the most, and the row
    of a table that ended growing a frame later was below the window (13 cases of `scroll-frames.mjs`, by the rule above).
  - On GitHub's Mac (virtual, `--snap`, 7 runs) the kept ones gain as much: a flick 3.34 to 2.41 ms, a hard one 6.24 to
    5.20, open steps 4.06 to 3.20, a writing agent 4.87 to 3.94, all 12 cases at the same place in every frame. But the
    largest part of its slowest frames is then laying out text (3.0 of a hard flick's, 0.35 on Linux), not the view.
  - What is left of a hard flick is Rune's by nearly nine tenths (Linux). Three places there, nothing changed:
    on a Mac the widths of the system's font, which is a variable one, are worked out anew for each glyph
    (`fill_hvar_advances`, `region_scalar`, though the font's setting is the same for all of them): about a quarter of
    the time for text in one profile of a hard flick, so up to 0.7 ms of its slowest frames. `is_text_hidden` goes up
    through all parents for each text in each painted frame: 6 % of a flick's instructions, 4 % of a hard one's. And
    showing a thread of 5,000 turns at its end works out the height of every row once (`resolve_all_stale`): most of a
    frame of 40 to 65 ms when it opens, none while it scrolls.
  - These times are of the window's thread only: with `--snap` the tool draws the last frame alone. With every frame
    drawn, Linux without a graphics chip has some seven frames of 13 to 25 ms in a flick, at each pass, before and after
    these changes. The software driver waits there when a layer gets a new texture (`create_image_view`; seen in two of
    them). GitHub's Mac has none of them: `Layers` stays under 0.7 ms in a flick, also with an empty shader cache. Its
    chip is a virtual one, so this says nothing of how long a real one takes, nor of Linux with a chip.

## Keys and the menu bar

- Return presses the focused button wherever Space does (`Cx::press_on_return`, for the
  whole window; a repeat presses nothing).
- Switched off (`App::bare_keys_approve`), until the user has said that they want it: Return
  approves and Escape declines the approval of the open thread that stands open in the pill while the
  keyboard is in no field, button or dialog (`keys.rs`, `app/asked.rs`). A card just up
  takes no key for half a second (or the double-click time), and as long after a key
  answered the one before or any other key was pressed; a held key answers once.
  `tests/it/answer_keys.rs` is the table of every key that answers, both ways. As a question's digits, the keys do
  nothing under a menu or a dialog, nor where they may be meant for a thread that has gone.
  Not as in the web app: no "⏎" hint on Approve, and no keys for the approvals of a
  subagent or side chat.
- What is typed while nothing has the keyboard goes to the end of the message (`composer.rs`,
  `typed_beside`), also over a selection in an answer, as in the web app; not after a press on a
  button or another control that is still there (`keys::notes_control`), which would have the
  keyboard in a browser.
- A second press answers nothing that was not there before the first. A key answers an approval or
  a question only once its card has stood for half a second (the double-click time, at most a
  second); a question counts again from each of its parts, and one out of sight takes no key
  (`Main::approval_settled`, `question_settled`). A key that comes too early for a question starts
  its time anew: the same digit again and again answers one part. When a question or approval goes,
  Return in the message field sends nothing for as long (`return_settled`), unless words were typed
  since: that is no second press. In "Trust this SSH host?" the keyboard is on "Cancel", so Return
  there gives up, and nothing is trusted. The keyboard does not go from a
  button of such a card to its neighbour (`keys::hands_on_nothing`; Rune's rescue pressed Skip);
  the buttons below a question, in the pill and in a side chat's field, are others for each part. After a choice made by
  key the keyboard is on the next part's choice, as in the web app. In a side chat it is in the field once the question or
  the approval is answered (`Main::compose_beside`).
  One rule says whose a key is (`Main::side_has_keyboard`, kept by `note_side_keyboard` before each key and in `poll`): with the
  keyboard nowhere, because its card is gone or switched off, it is still for the side chat in the pane that had it last or
  was pressed in, until the person is at something else in the window. A press on plain words gives the keyboard to the pane
  as a whole (`surfaces::PANEL`), which counts as nowhere. So a digit, a letter, Return or Escape never falls
  through to what the thread beside it asks, nor to its turn, queue or message (`shortcuts::is_of_the_message`).
  Those keys do in the side chat what the buttons at its field do (`Main::run_in_side`): Escape is Stop, which the web app
  has not there; the model, the effort, what the agent may do and the branch; and its own queue, as in the web app
  (`SIDE_CHAT_OWN_COMMANDS`). That queue stands over its field, drawn by the thread's view (`queue_view::beside`): what acts
  on a queue or on the edit of a message in it takes `side`, the side chat or none for the open thread. The edit of a side
  chat is kept with its field (`Chat::edit`), below a question that comes meanwhile; its own words are then in
  `Chat::words_aside`. A thread has one edit, also where it can be read as a side chat and in the main view: it goes to the
  view that is left, or to the one where "Edit" is pressed (`Main::take_edit_over`), but not while
  a pasted key waits in its field. The side chat's "Send now" does not look
  at a missing folder, as its field does not: the server says it. Without a field of its own (`Main::writes_beside`) a letter
  goes nowhere. A thread beside a workflow's run counts only in the pane with that page (its queue's two keys work there, the
  others that `run_in_side` knows do not), where plain digits and letters are the page's. A card that goes, whoever answered,
  gives the keyboard to the chat's field, unless something else waits there. A side chat has the approvals of the thread it
  came from among its entries: only one that waits in it is its own (`Main::side_asking`), and one that waits nowhere any
  more is not decided at all. `tests/it/answer_twice.rs`, `tests/it/no_skip.rs`.
- The pointer is held back in two cases (`steady.rs`). The second of two quick presses at one place
  answers, sends, stops, removes and moves nothing. And, a wanted difference to the web app, which has no such
  guard: one press does nothing on a button that answers an approval or a question when that button
  has just come to where the pointer rests, by a new card, a list that closes, a new message or a
  card above that is answered. It holds for 0.5 s after the button came, 0.7 s where it slid there
  (from when it starts to move). A pointer that moved more than 3 points since is meant at once, and
  so is one that was on the button before. The press is not given to what was there before.
  `keys::comes` marks each such button; one that answers and is not marked is not guarded.
  Send, Stop and "Resume thread" take each other's place by themselves (a dictation that ends without
  words, a turn that ends) and are marked too; their presses go through `keys::meant_here`.
  `tests/it/double_press.rs`, `tests/it/moved_button.rs`.
- Escape never takes the keyboard from a message field, the thread's or a side chat's
  (`composer::escape`). From the thread's field or a side chat's it stops the turn of
  that one, and only while the field is empty (`Main::is_message_empty` and `is_side_empty`, the web app's `composerShortcutEmpty`: no words but spaces, no
  file, no question, no queued message being edited, nothing being dictated). The edit of a queued
  message ends with "Cancel", not with Escape. `tests/it/escape_words.rs`.
- A press on "Next" or "Previous" between the parts of a question leaves the caret in the answer,
  in the thread and in a side chat (on a wide screen the web app's buttons take it, and the next
  letter typed brings it back). Left and Right go round the buttons of an approval, but "Review
  diff" is none of them. `tests/it/card_keys.rs`.
- As in a web page: a sidebar row is a stop of Tab, and the Menu key and Shift+F10 give its
  menu; the file tree and the Changes tab's file list take arrows (Right and Left fold, and go
  into a folder or to the one above);
  a list of the Changes tab opened by the keyboard has it and gives it back to its button;
  Escape on "Add environment" does what "Cancel" does; Tab reaches the pin and the
  "Project settings" sign of a project's line; F2 renames the row that has the keyboard.
  Missing: F2 right after a click on a row.
- With ⌘ or Ctrl a keyboard gives a letter as `Key::Command`, not as text. A
  shortcut asks `keys::letter` (`app/src/keys.rs`), and its test sends what a
  keyboard sends (`app/tests/it/keys.rs`).
- On a Mac, Rune and winit give the app menu, Edit and Window. `app/src/menu.rs`
  adds Settings, New Thread and View. Its entries let the window take their key
  first, so a key is handled once. "Paste as Text" and "Delete" send a key, as Rune has no
  command for them. A field without a ⇧⌘V of its own gets ⌘V. "Delete" is for fields only, and with
  nothing chosen it takes the letter before the caret. File > "Close Window" is the red button
  (`close_requested`), without a key: ⌘W closes a tab. Missing: Speech, AutoFill and Services, which Rune does not
  give to a view of its own.
- "Select All" of a right press is `select_all.rs`: in a field on a Mac by `Prose`, in the texts of a
  conversation or a file by `one_selection`, which also makes them one selection.
- A Mac app may copy words as RTF only. Rune then gives HTML and no text; `writing_view::words_of`
  takes the words out of it for the message field, a side chat, an answer and the report box.
- In a window under 512 points the list of threads gives way (`Main::list_gives_way`) and comes back
  with the width. The user can show it there; it then stands beside the thread, not over it.
- A key press goes through the server's bindings (`config.keybindings`, so a key changed in the web app works at once) to a command
  (`client/src/shortcuts.rs`, the web app's matching, recorded from its code by `client/tests/upstream/keys.mjs`) and the command to
  its function (`DONE` in `app/src/app/shortcuts.rs`; the head of that file says how to add one). `WAITING` there names the commands
  without a function; a unit test holds the two lists against the defaults. While a terminal or the browser's page has the keyboard,
  only `thread.previous`/`next` come first; the rest is the app's only if that leaves the key.

The list of threads without a mouse (`app/tests/it/list_keys.rs`): Tab stops at each card before the card's own Snooze and
Settle, as in the web app; Return and Space press what has the keyboard, and it keeps it: hiding the sidebar moves it to the
button that shows it. The menu of the open thread's row says the keys that act on it; another row's does not, as they would not
act there. A test counts the stops: a new button in a card belongs after the card.

- What is in front of the window is read from what was drawn (`app/src/front.rs`): `view` looks through its elements
  for one that is modal and no list, and keeps the answer in `Main::front`. A new dialog is known without being named
  anywhere, since every dialog is `modal`. Behind one no command of the thread or the list runs (send, stop, settle,
  commit, scripts, tabs, recent threads), nor the same entry of a Mac's menu bar, which gets a key the window has left;
  behind an `alertdialog` none at all. What works in a dialog is in `Main::passes_dialog`. The palette, the settings,
  the usage page and the theme editor ask their own state. `keys::uncovered` stays for keys without a modifier: it
  also knows menus, but answers after the key was taken. `tests/it/modal_keys.rs` opens every dialog of every scene
  and presses every command.
  Not as in the web app: there only some commands ask (settle, pin, the title, the stash); sending a waiting message,
  a rebound `thread.stop`, project scripts, a new thread, "Go to file" and going back do act behind a plain dialog.
  Under an open menu or list the ten commands of `WAITS_FOR_LISTS` do nothing, as there. The rows of a conversation are
  drawn after `view`, so a list that hangs in one says itself that it is there (`App::lists_in_rows`). ⌘W is always taken
  (`keys::keeps_window`): Rune closes the window for one that nobody took.

Row 57 (every default key): the commands whose function the app has are in `DONE`; those that only do what a command
says are in `app/src/app/shortcuts/commands.rs`. A project's `script.<id>.run` runs its action. `WAITING` names the rest:
the themes' two (their builder wires them), a thread's own window, and the web app's scrolling workspaces (a Labs feature
there, off unless asked for, which the app does not have: eight commands). The Keybindings page leaves out the last nine,
as the web app does the workspaces' with the feature off. A unit test holds the two lists against the web app's table.

- `rightPanel.toggleMaximized` is the web app's `toggleThreadSidePaneFill`: what stands beside the conversation fills
  the window (opened first where there is nothing), and the next press shows every pane again.
- `composer.dictation` starts or writes down; keys held for 300 ms end it when let go (the web app's "auto"; its two
  other modes have no setting here). `composer.host`/`cycleHost` are for a new thread of a project on several machines.
- `layout.shortcutSheet`: `client/src/shortcuts/sheet.rs` says what stands on it, `app/src/shortcut_sheet_view.rs` draws
  it; also in the palette. Written from `LayoutShortcutsOverlay.tsx`, not recorded from it. The web app's menu that
  shows while the layout modifiers are held is not built.
- `workspace.focusNext`/`Previous` (F6) has the messages over the window as its last stop while one is shown. The web
  app's handler takes F6 before its toasts' own, as far as its code says; this stop was asked for here.

The switcher of recent threads (`thread.recent.next`/`previous`, which have no default key): `client/src/recent_threads.rs`
(which threads, what a key does; recorded by `tests/upstream/recent_threads.mjs`), `app/src/app/recent.rs` and
`app/src/recent_view.rs`. A visit is noted when the window is woken, so a thread that was left again before that is
not among them.

The settings page "Keybindings": `client/src/shortcuts/page.rs` has what its lines say (recorded by
`tests/upstream/keys_page.mjs`), `app/src/app/shortcuts/settings.rs` the edit and the two calls
(`server.upsertKeybinding`, `server.removeKeybinding`), `app/src/shortcuts_view.rs` the page. While keys are recorded
`press` gives every press to the line and to nobody else. The lines stand in parts (Navigation, Threads, Composer, …;
`page::parted`), and the commands have the names of refurnish and of the pinned web app ("Composer: Effort"); the rest
is recorded from the redesigned one. Against the web app: a condition is only typed (no builder of groups and
negations), a line's menu is always in sight, and the list of commands of a new binding is a plain one.

The settings page "Projects" lists the projects of all machines by name, each with its machine (with more than one
known) and its folder. A project that several machines have is a line for each.

What is left of row 57: scrolling workspaces (the Labs setting, a strip of columns that scrolls sideways, several
workspaces, the overview of them: about the size of a row of its own, `layout/Overview.tsx` alone has 1,400 lines).

## Quoting an answer

"Cite" over a selected part of an answer, its comment, and the card of a sent
quote: `client/src/quotes.rs` and `quotes/stream.rs`, `app/src/app/quotes.rs`,
`app/src/quotes_view.rs`. The words of a message carry a quote as its link; the
field shows the link as a chip (a `TextEdit` pill whose id is the link), and the
draft is kept as the words (`Main::draft_words`).

- A quote's place is counted in the answer as the web app reads it off the page.
  `stream.rs` builds the same text from the Markdown, compared with the web
  app's own code on a page made of it (`client/tests/upstream/quotes.mjs`).
- Which of two equal texts is selected comes from Rune's keys on its path
  (`b<n>`, `i<n>`, `r<n>`, `c<n>`). A Rune that keys Markdown otherwise makes
  the first of them win again.
- A press on a sent message's card goes to the quoted message, in this thread or
  another. The light on its row, and on that of a search result, goes by itself by
  the times of `AssistantCitationSource.tsx` (`app/src/app/find/light.rs`). The row
  stays `Main::found_row` after it: the parts opened for it must not close. Missing:
  the web app lights the quoted words alone, which may run over several blocks, and
  opens its find in the thread for a search result.
- A `t3-context://` link in the words is a chip too, whatever its kind.
  `quotes::context_links` reads them; what a kind's record is belongs to whoever
  writes it.
- A press on a chip is the input's (`on_pill_press` on the builder, not on the
  built element, where it never arrived).
- Missing: the pencil on a quote's chip (a press on the chip opens the comment;
  "✎" is not in the font, and a pill has no second icon).
- The comment is dictated from its popover (`app/src/app/dictation/comment.rs`).
  The field holds still while it is recorded; "Save", "Send" and a press beside
  the popover wait for the words; Escape drops the recording first. A thread
  left meanwhile gets the words in the chip's comment; a chip that is gone, in
  the message field. The live words stand under the field, not in it.

## Chips for files and skills in the field

A file chosen with `@` and a skill chosen with `$` are pills too: what is kept, copied and sent is the
source (`Main::draft_words`). What counts as one is the web app's rule, ported in
`client/src/composer_tokens.rs` (compared with its code by `tests/upstream/composer_tokens.mjs`).

- A word the caret still stands in is not made a chip while it is typed, and nothing is after an undo
  while a redo waits: either would take the undo away again.
- Missing: a press on a file's chip does not open the file (the web app's does). Formulas between `$`
  are told from skills only roughly. A skill in a side chat's restored draft is a chip once typed in.

## Pictures and files in the words of a message

A picture or a file that is attached stands in the words at the caret as a chip with its name, its
size and a small picture or the file's sign (`app/src/app/attached_words.rs`). The words carry the web
app's link (`![shot.png](t3-context://v1/image/image_…)`, `[a.txt](t3-context://v1/file/file_…)`), and
the message's `context` a record for every attachment, named in the words or not
(`client/src/attached/words.rs`, compared with the web app's code by
`tests/upstream/attached_words.mjs`).

- As in the web app a picture has a chip only where the message says something; without words it is
  a tile over the field. A file always has one. The tile of a picture stays beside its chip; a file has
  a row over the field only when it did not arrive, or is a voice message.
- What is read or made smaller beside the window comes to the place it was given at: the words that
  stood before the caret then. Several of one paste come one behind the other.
- The chip and the attachment are one thing: Backspace, Delete, a cut, the tile's cross and a failed file's row
  take both, an undo or a paste brings both back (`Main::follow_chips`, the last 20 are kept). The
  server's copy goes at once; what comes back is sent up again. In the web app the tile stays when the
  chip is deleted. A link in a block of code is no chip and keeps its attachment. A chip of something
  this app does not have (copied from a sent message, or out of a queued one) becomes its plain name.
- Labels are not kept with the words. `chip_label` knows them from the attachments the app has read
  (`note_all`), so those are said before the words are shown.
- A press opens the picture or the file, or sends one that did not arrive up again.
- A message being edited in the queue sends only words, as before.

## A path in code

Inline code of an answer that names a file is a link to it (`client/src/code_path.rs`, the web
app's rules, its answers recorded by `tests/upstream/code_path.mjs`). Unlike the web app: it is
the code in the colour of a link, not a chip with an icon and the file's name alone; a folder stays
plain code, since the file pane opens none. Rune keeps no parsed document for words with such a link, so it is only asked for
where there is one. What surprised: a bare `notes.md` is no link in the web app either, only
`notes.md:12` or a name with its folder.

## A file that is not where its link says

An answer often names a file by its name alone, or from a folder inside the project. A press looks
for it before it opens anything, in the web app's order: the thread's folder, the server's other
projects, where the agent's commands went, its subagents' worktrees (`client/src/file_by_name.rs`,
answers recorded by `tests/upstream/file_by_name.mjs`; `app/src/app/link_seek.rs` asks). What the
user opens meanwhile stays. The link's menu searches when it opens, and an entry taken before the
answer is here waits for it (`links::State::taken`); only "Open diff" does not. A failed search leaves
the path as it is written. A path in inline code is looked for too; one that leaves the folder with
`..` never is. A chip in a message of the user opens as written, a file link in one is looked for. A
link in a side chat or subagent begins at that chat's own folder (`Main::link_folder`); the panel reads
from the open thread's, so a file of another folder is opened by its full path.

## A sent message's words

Drawn as Markdown, by the web app's rules for a user (`USER_MESSAGE_MARKDOWN`).
Rune has a switch for a new line that stays and for tags that stay letters; the
rest `client/src/sent.rs` writes into the Markdown: a single `~` stays, spaces
before a line stay, a chip that takes a press is a `t3-context://` link drawn as
a pill and one that takes none is code. Copy, edit and going back take the words
as sent. Unlike the web app: a list whose numbers do not go up by one shows as
typed lines (Rune cannot set an item's number); spaces before a line inside a
list or a quote are dropped; the chip of a pasted key takes no press.

A file link named by its file, and `$name` of a skill the thread's provider has,
are chips (`client/src/sent/mentions.rs`); the words stay as typed otherwise. A
file chip wears the file's sign and opens it; a skill chip shows what the skill is
for. A message with a `$` asks for the folder's skills, and its row is drawn anew when they come
(`told_events`, `Main::scanned`); asked before there is a connection, they are asked for again with
it. Two files of one name in a
message are told apart by their folders (`file_link::parent_suffixes`).

### From Return to the server's row

- Our own row of a sent message has the server's name for it from the start
  (`turn-item:message:<id>`, `userTurnItem` in `IdAllocator.ts`). By another name it would be a
  second element: the row that had begun to unfold was thrown away and the server's put in, two
  frames later on this machine.
- The drawing that first shows it lands at once, whoever sent it (`app/news.rs`, `News::hold`).
- Rune calls the view again within one frame until its lists know how high their new rows are. What
  a view takes away in its first call is missing in the one that is shown: so what was asked of
  `News` lasts until the window next hears something (`News::over`). Before, Send and Stop faded
  over each other for ten frames whenever the turn and the list of threads changed in one frame.
- The dots come after 300 ms and say "Sending message"; "Waiting to be read" is only said of what the
  server has.
- The send button keeps its look until Stop takes its place, in a side chat too: until the server
  tells of the message's turn, which can be later than its row (`Begins` in `app/on_its_way.rs`).
  On a slow line or while a picture goes up it is dark that long, and takes no press.
- The room of the pill under the conversation is there with the message, not only with the turn
  (`Main::pill_comes`): else a message at the end of a thread moved up by 40 points a second time.
- A thread is at work from the key on, as in the web app (`useLocalDispatchState`): the pill says
  "Working", in a side chat the line under the message (`Works` in `app/on_its_way.rs`). The time
  counts from the key to the end of the turn in this window and not by `startedAt`: the server's clock
  can be another one, and the time would jump when it tells of the turn. "Worked for" and a turn begun
  elsewhere have the server's time. Stop waits for the turn, as there is nothing to stop: until then
  Escape does nothing. What waits in the queue or goes into a turn that runs begins none.
- The first message of a new thread: from the press on, the page, the tab and the details card are the
  thread's (`Main::draft_page` is none once it is sent; `Main::new_draft` stays until the server has
  the thread, and is what the commands ask). The field lands at the bottom at once, as in the web app
  with its default of no panel animation (`resolveDraftHeroState`). The tab has the title the server
  is told, the card the branch it was asked to start from, which takes no press yet. When it is
  refused the page it was written on comes back.
- The server answers the launch before a new worktree is made, and the list then has the thread in the
  project's own folder and without a branch. Until the folder is there `Main::makes_worktree` keeps
  "New worktree" and "From main" (`resolveEffectiveEnvMode`), and the branch takes no press: its list
  would be that of the project's folder (`Main::branch_waits`).
- A second message waits until the list has the thread (`would_overtake`). A model or an access chosen
  meanwhile is that message's: `Field::settle` drops a choice only once the thread has it. It is queued
  or steers as its key and the setting said when it was sent off, although nothing runs yet: a turn
  that a message on its way or "Retry" begins counts as one that runs (`Main::turn_is_ahead`), for
  the keys and the button too. Only where no turn was ahead is it decided when it goes (`Held::idle`).
  One that steers says so to the server (`Outgoing::follows`, `deliveryIntent: "steer"`), as the list
  may not have the turn yet: with "auto" the server queues it behind a turn that is not ready. A steer
  that is early is kept in the queue until the provider's turn runs, and goes into it then
  (`steerWhenReadyRunId`). A T3 Code server from before 2026-11-11 refuses it, and the words come back.
- While the server keeps an early steer in the queue, the app that sent it keeps it in the conversation
  (`Queued::joins`, `Joining` in `app/on_its_way.rs`), else it would jump to the queue and back. Whatever
  shows or changes the queue asks `Main::waiting_queue`, which leaves it out. It goes to the queue once it is
  held, once that turn is over, and when the agent was at the turn for 1.5 s and did not take it. Another
  device, and this app after a restart, shows it in the queue, as the web app does.
- Copilot takes no message into a turn, and its turn cannot be begun again with one. The server would
  refuse an early steer, so it is queued whatever is pressed, and the button says so
  (`Main::takes_none_yet`): by the session's capabilities, and before there is a session by the agent's
  name (`catalog::takes_early`).
- A turn that is being stopped counts as running until its agent has ended, and the server refuses what
  is meant for it: what is sent then is queued (`Main::is_stopping`, by the press here or the server's
  word). The press is forgotten once its run has ended (`settle_stops`), as `prepared-run.retry` begins
  the same run again. A message from before the Stop that is still on its way comes back if the Stop was
  pressed here (`Sending::stopped`), and is sent once more, queued, if it came from elsewhere
  (`Sending::goes_after`).
- A message waits in the field also while the one before it, or a "Retry", still sets another access,
  leaves plan mode or compacts first: those go to the server one after the other, and a second message
  would be there before the first.
- Rune takes the keyboard from a field when a button is pressed. Send, in the thread and in a side
  chat, leaves it there (`preserve_focus_on_press`): the next key is for the next message.
- The end of a turn is one frame. The conversation and the list are two streams, and the turn of a
  message in the queue is a third piece of news: what the server said is kept back until all of it is
  there (`doing::awaited`, `Main::whole_ends`), for 100 ms at most, and for 250 ms in all where the
  queue goes on. After that the end is shown as far as it is known, and nothing is kept a second time:
  an error after which the turn goes on is waited for once. An answer to a command ends the wait too,
  as it was said after the news. Only threads on a pane count, not one that is loaded ahead.
- A new thread's row is in the list from the press on (`app/threads/starting.rs`), made by the code
  that makes the server's rows. Only the lists have it (`Main::listed_shell`): whatever asks if the
  server has a thread asks `view.shell`, which does not. It says "Setting up", the first word of the
  server's own, and is dated after all others of that server, whose clock may be ahead. The web app
  waits for the server. Not for a message to several models: the server makes those threads.
- While a message waits in the queue the list's row names that message's run as the newest, which has
  not begun; the one at work is `activeRunId` (`Facts::runs`). The rows of the tests are upstream's own
  (`client/tests/upstream/queue_rows.mjs`). A held message does not begin, and is not waited for.
- The answer goes up when its work closes (`app/fold_closes.rs`). A growth stack fades what leaves
  first and closes after, so the answer would go down and then up; an offset over rows that are
  already at their places goes one way. How far is read, not counted: Rune calls the view again
  in the frame in which a place it read has changed, so the first call has the old place and the
  next the new one. The place in the window is read in these two only, as each step of a scroll would
  call the view for it: the scroll has then held the first row in sight, but is not yet pulled along
  by an end that is over it (`Spot::most`).
- What goes with a turn goes at once, also where a letter is typed in the same frame (`news::drawing`).
- An answer that ends while one looks at it is not "Done" for the time the visit takes to the server
  and back, as it is in the web app: the list shows the visit at once (`Main::show_seen`), and what
  the server says instead when it refuses it, or once it tells of another visit. What ended while the
  user was elsewhere stays "Done" until the server has heard that they are back.
- "Mark unread" stays until the next answer while the thread is open (`Visits::mark_unread`): the web
  app tells of a visit again as soon as the server writes the thread's title.
- The pill keeps the name of a step for a second after it. Else it said "Working", and changed its
  width, for the two frames between the last words and the end of the turn.
- `tests/it/send_flow.rs` looks at every frame from the key to the turn that runs, and from the last
  words to after the end. A change to this flow gets a case there.

## The terminal

A tab below its thread: Ctrl/⌘ J, or a new tab → Terminal. `alacritty_terminal`
(Apache-2.0) is only the grid and the parser; the server owns the shell.
`client/src/terminal.rs` and `terminal/vt.rs`, `app/src/app/terminal.rs`,
`app/src/terminal_view.rs`, tests with a real shell in `app/tests/it/terminal.rs`.

- While it has the keyboard, Ctrl keys go to the shell. ⌘ keys stay the app's,
  and Ctrl+Shift+C and V copy and paste.
- Closing a tab asks first: it ends the shell and clears its history
  (`terminal.close` with `deleteHistory`).
- `terminal.attach` releases one chunk per Ack, so the client may not batch
  Acks for it (`client/src/rpc.rs`).
- `terminal.open` comes before the attach with `resume`: a server that was away
  starts the shell again, but a closed terminal stays closed.
- One that the server already runs is only attached to: `terminal.open` with another
  folder or other surroundings would restart it and end what runs in it. So a tab that
  is not new waits for the server's list (`subscribeTerminalMetadata`), or for the word
  that there is none.
- Every terminal the server lists for a thread on the screen has a tab, also one that
  another client or an action of an older version left (`take_in_terminals`): next to
  the thread's other terminals, else behind the conversation, where ⌘J puts them too. Its × ends the shell also when the tab was never looked at.
- A project action runs in the thread's idle terminal, the one in front first, and shows
  it (`terminal_for_an_action`). It gets a new one when all are busy, when the server's
  list is not known, or when the action stops on settle; a setup script's shell is never
  used. As in the web app, a second press before the server has said that the first one
  runs goes to the same terminal.
- A tab splits right or down into up to four parts (`app/terminal/split.rs`), each
  with its own shell and keyboard focus. The split tabs are kept on the device for
  each server and thread (`client/src/terminal/kept.rs`); a part whose shell the
  server no longer has is left out when the app starts again.
- A scrollbar where there is history; a middle click on Linux pastes the
  terminal's selection; Ctrl+C off a Mac copies a selection and lets go of it (on
  a Mac it stays the shell's); the tab's words say "Process running", "Last
  command failed" or "Idle". "Add to chat" leaves out concealed text (SGR 8),
  unlike a copy.
- The cursor of the terminal that has the keyboard blinks (500 ms) unless the program asked for a
steady one (DECSCUSR, mode 12); it stands under reduced motion and in a window that is left. A selection
held above or below the grid scrolls on every 80 ms, 1 to 15 lines the further out.
- Not tried: a Mac, an input method, a screen reader over the grid.

## The preview browser

A tab beside its thread: a new tab → Browser, where the server has one. Rune has no web
view, so the app does what the web app does in an ordinary browser: the server's
headless Chrome draws the page and `/api/preview-stream/ws` sends pictures of it,
with the pointer and the keys going back. `client/src/browser.rs` and
`browser/stream.rs`, `app/src/app/browser.rs`, `app/src/browser_view.rs`, tests
with a real page in `app/tests/it/browser.rs`.

- A picture is read on the socket's task and put into the image (`rune::Pixels`),
  which draws that image again and nothing else: a page that rests draws nothing.
- Only the tabs that are shown have a socket, one for each pane. A page the agent
  opens stands behind what is shown beside the conversation, and waits there where
  nothing is; only one it asks to be looked at is shown, never with the keyboard.
- A closed page comes back with "reopen" at its address, as a new tab of the server's.
- The page takes its size from whoever moves it, so the size is said again when
  control comes to you.
- Files for the page, downloads, a server's sign-in, the agent's pointer, the
  "more" menu (hard reload, appearance, zoom, clearing cookies and cache) and
  the device toolbar are in `browser_extras*.rs`. Files are read and written
  only by `client/src/browser_files.rs`, which sends the session's token.
- An upload is under 50 MB together (the server's browser engine). A download
  is `<name>.part` until all of it has come. A change or a file whose answer is
  lost is said to be "not known", not failed.
- On macOS a download gets `com.apple.quarantine` through `/usr/bin/xattr`;
  not tried on a Mac.
- With a locked shape the other side follows when the size is applied, not as
  it is typed. The toolbar applies when the focus leaves it.
- A profile other than "Default" and "Incognito" has no name here: the web app
  names them from its own settings.
- The web app has no find bar, screenshots or element picking for a page the
  server draws, so there is none; ⌘F on the page says so.
- The preview's keys (⌘R, ⌘L, ⌘F, ⌘= ⌘- ⌘0) stand in the table of
  `app/shortcuts.rs` and, as in the web app, go before the page that has the
  keyboard.
- Missing: sound and input methods.
- Missing too: the empty tab's list of pages used before.

**A tab in this computer's web engine** ("Open pages on this computer", on by default). The page runs
in the system's engine and no picture comes from the server: `app/browser/here.rs`, `web_engine/tab.rs`;
on Linux WebKitGTK by `web_engine/linux/tabs.rs` and `web-linux/tabs.c`, on a Mac WKWebView by
`web_engine/mac_tabs.rs` and `vendor/wry/src/wkwebview/tab.rs`.

- For the panel it is a tab like the others. What its page asks and hands out is put into the words of
  the server's socket, and what a person does goes to the engine: dialogs, sign-in, files, downloads
  and the address row are drawn by the same code.
- A pinch is for a page what it is in Chromium: `wheel` with `ctrlKey`, `deltaY` = -100 * ln(scale). To the server's browser
  the app sends that (`browser_view.rs`); the server keeps it from scrolling (`talia-preview/data/control_wheel.js`), and a page
  that does nothing with it is not magnified. On a Mac's own page `vendor/wry/src/wkwebview/pinch.js` makes it of WebKit's
  gesture events. WebKit decides with `gesturestart` whose the pinch is, so the page is asked there with a wheel of almost
  nothing, and once the other way: one that goes a fixed step for every wheel takes a step too many. A page that stops the
  wheel on its way without preventing it is scrolled in the server's browser. In WebKitGTK a pinch does nothing: it would scroll the page.
- It is on for whoever has chosen nothing (`browser_settings::starts_on`), but not before macOS 14, whose WebKit keeps no
  sign-ins for a profile. Off was the default once, and then a switch that was put back left nothing in `preferences.json`.
  So the first start of a version with the new default settles it, once and before a page can run
  (`Store::settle_browser`): `browser/profiles` is there and no value means that somebody had it on and switched it off, and
  stays off. Only a browser's tab makes that folder. That it is settled says a file of its own, `browser-settled`: a damaged
  `preferences.json` is written anew without what stood there. Until it is settled it counts as off. From then on the switch is
  always kept, also as what is the default; the row's arrow and "Restore device defaults" forget it.
- The tabs of a server on another computer run here only where that server lets others reach its ports
  (`may_forward`), as in upstream's `previewRuntimeFor`: else all of them are in its browser, not only its `localhost`.
- A tab that is in the server's browser stays there with its sign-ins, also when the server starts again: the app
  asks for the new one with `headless: true`, talia's own field of `preview.open`. A server without it lets the app draw it.
- The app starts with a tab that ran here before: its pictures are not asked for until the server knows this app, for at
  most three seconds (`waits_for_hosting`). The server would give the tab to its own browser, and that for good. The three
  seconds count anew once the server's folder is known, after an update two seconds after the start (`Updater::proving`).
  Once the server has refused this app, since another one has its tabs, it is one second, also where it did so long before.
  No wait where the local server is off. The same counts when the connection to the app breaks and the server goes on, for a tab
  whose page has not begun.
- A tab that a restart of that server took is opened again only when the server knows this app again (`holds_lost`), else
  after the same time as this app's own tab (`runtime: "desktop"`): it stays here either way, but agents do not work in it then.
  So does one whose page has not begun since the app was started (`Tab::was_here`), but not one that another app drew.
  The app signs in anew when its own server takes the place of one that it had not started, or cannot have its port again:
  the new screen then knows the tabs of the old one as those before (`Tabs::signed_in_anew`) and loses them in the same way.
  `scripts/mac-run` tries both for real (`server_again`): signed in on a page, the server ends, the app starts it again.
- A new tab waits until the server's settings are there (`waits_for_settings`), which come after its threads: they say
  whether a server elsewhere lets others reach its ports. After 15 seconds the person is told that it was not opened.
- With the server on this computer new tabs are the server's own and agents work in them too: see "An agent in a
  tab on this computer". Of a server elsewhere, and before the server knows this app, it is so:
- The server keeps the session as it does for upstream's desktop app (`runtime: "desktop"`,
  `preview.reportStatus`) and tells agents that they cannot use it. Such an id has no epoch in it, so
  this device writes down which are its own (`browser-tabs.json`) and shows no others. A server that
  starts again counts from one again: a page whose tab is lost has a name of its own until the server
  gave it another tab, and the server is told nothing before it has said which run it is in.
- Each profile has a folder below `browser/profiles/<server>` of the app's folder; Incognito's data are gone
  with its last tab. On Linux one process of the engine runs for each profile and keeps all in there. On a Mac
  the system keeps it under the profile's number (`WKWebsiteDataStore`, macOS 14; before that until the app
  ends), and the folder only says that there is one. All of a server's goes when the server is
  removed from the device (`Engine::forget`). An engine that still uses a store cannot delete it, so the
  folder gets a file `gone` first and is tried again for a minute, and the next start of the app takes
  what is left (`Engine::sweep`). A page runs from when its tab is first shown until the tab
  is closed, also unseen; at most 60 of a server's.
- `localhost` of a server on another machine is not this computer's. On Linux the page comes from there
  (`client/src/browser/door.rs`): the engine gets a SOCKS proxy on this computer, and each connection to
  `localhost`, `*.localhost`, 127.x or `::1` rides a socket of its own to the server's preview tunnel. The page
  keeps its address, so cookies, sockets and hot reload work. With the server on this computer nothing of
  this is there.
  - WebKitGTK can only send everything through a proxy, not just some hosts. So the door is there only while a tab
    of the profile is on such an address: `tabs.c` holds the load, says `local`, and goes on once the app
    answers `door`; ten seconds after the last use it says `free`. A page that is being left counts until the next
    one is there. Meanwhile other sites of the profile go through the app too, which looks their names up
    itself and connects to the address it looked at, never to one of this computer's own.
  - WebKit breaks off what it is loading when its proxy changes. So a door waits with its end up to two minutes
    while something else loads. Its coming, and what a page streams without an end, cannot be helped.
  - A computer that has a proxy of its own gets no door (`Why::Proxy`): the other tabs would go past it.
  - Any program here can connect to the port. Those of other users are turned away, and the key is 128 random
    bits, new for each door, which go to the engine over its own socket only. The port of a door that is shut is held
    for three seconds more, so that nobody is told the key in its place.
  - Rules in the engine (`make_rules`, the hosts in `web-linux/own-hosts.h`): a page of another site gets nothing from any `localhost`, by
    whatever it asks and also after a redirect (but for one way, see "The local network" below), and without a door no page does. A door that is lost while a page
    still counts on it leaves the engine at a port where nothing can listen (`SHUT`), for ten seconds: then other
    sites load again, and the page needs a reload if a door comes later. Before WebKitGTK 2.52 such rules
    do not hold for service workers, so there a page has none while the server is on another computer.
  - A page of another site can still send the whole tab there, as in every browser; a sign-in needs that. Nothing
    tells its frames from itself when they ask, so it can have the door opened, for nothing, a few times. A frame
    of another site inside a page of `localhost` is not held off. A site's own name that leads to 127.0.0.1 reaches
    this computer while there is no door, as in every browser.
  - The engine connects to where a pressed link leads before it asks whether it may. So a link of another site to
    `localhost` can knock at that port of this computer. Nothing is sent.
  - The tabs of a server that is not on the window are not listened to, so its door stays until it is shown.
  - The server refuses its own port. What did not come through is said by its reason (`Why`).
- On a Mac the same door is used in another way (`Door::standing_in`), for WKWebView never asks a proxy for
  `localhost`, but does for names below it. So the engine knows the server's `localhost` as
  `talia-xxxxxxxx.localhost` (`client/src/browser/stand_in.rs`): eight signs of the profile's number, so what a
  page keeps is found again; in Incognito they are random. The person, the panel and the server see `localhost`.
  - `mac_tabs.rs` and the vendored `wry/src/wkwebview/far.rs`: whatever leads a tab to `localhost` is stopped and
    asked for again under the other name, with its method and body. The store's proxy counts for names below
    `localhost` only, so other sites go their own way, and it has no way around: without a door it is a port of the
    app's that hangs up. One that is only free would not do: on a Mac any program can listen on it, also below 1024. A
    change breaks off no load, so a door goes ten seconds after its last use. A download from there is a use.
  - The door serves only the names of its own profile. In plain HTTP it puts `localhost` for the other name on
    the way to the server, and back on the way from it: in heads, and in texts, which it asks for uncompressed.
    Upstream's iOS app changes `localhost` alone; here `127.0.0.1`, `[::1]` and names below `localhost` are changed too,
    since WebKit asks no proxy for them either.
  - What a page sends has `localhost` again whatever kind it is, so that a file which it was given and saves is the
    file that was there. Its length is said before it, so it is held for that until it is sent: up to 32 MB,
    and 64 MB for all that is over 1 MB of one door. More than that goes as it is and can have the other name in it, since
    some servers take a body that says no length (`Transfer-Encoding: chunked`) for an empty one. So do compressed bodies,
    those with lengths in them (protobuf, MessagePack), parts of a file, and what comes with a checksum or an `Expect`.
  - What stays as it is: names in WebSocket messages, both ways, so a page that saves over a socket can save the
    other name; in answers compressed all the same; and those a script puts together. A script with a checksum that names
    `localhost` does not run. A page reads the other name in `location.hostname`, shows it where it shows an address, and
    a link that is copied has it. Sites that it loads from can learn it. A `blob:` page in a tab of its own gets nothing
    from the server.
  - Rules in the engine (`browser::rules::server_elsewhere`): no page gets anything from this computer's `localhost`, and only a page
    of the other name gets something from there. A page of another site can send the whole tab there, as on Linux.
    WebKit before 624 (Safari 26.4) has no service workers in such a tab while the server is elsewhere, since the rules are
    not known to hold for them: `lets_workers`, by a list of features that is not public. Without the list there is no
    door. No rule holds for where a download is led, so `Load` asks: another site's never goes to `localhost`.
    WebKit asks that only within a site, and makes an ordinary link of a download that leads to another one. It connects
    to where a link leads before it asks whether it may, also to this computer's port, and sends nothing then.
    Where an address leads is judged by all of it, and only what the app is told is cut: a page can put the host behind
    any number of signs.
  - `https://localhost` has a certificate for `localhost` and not for the other name, and macOS 13 has no proxy for
    a store. An address of that kind that is typed opens in the server's browser; for one that a page leads to, the
    tab says so, with a button to go on there.
  - Tried on macOS 15 and 26. There is no macOS 14 to try it on.
- The local network (a router, a printer, another computer at home) is for pages that are there. Chromium asks before a
  public page may reach it, and upstream's desktop app says no to that (`BrowserSession.ts`); WebKit has no such question.
  So a list of rules does it, on both systems and wherever the server is: `client/src/browser/rules.rs` for a Mac,
  `make_rules` in `tabs.c`, both from `web-linux/local-hosts.h`. Without the list no page is loaded at all.
  - What counts: the ranges of the Local Network Access draft, names of one word, and endings that no public name has
    (`.local`, `.lan`, `.internal` and others). A page on such an address may ask as before, and so may one on
    `localhost` when the server is on this computer; `localhost` of another computer is not near this one's network. The
    person can go there from anywhere. It holds for what a page loads, frames, redirects, sockets, workers and service workers,
    these as tried on macOS 15 and 26 and WebKitGTK 2.50 and 2.52. A public page gets to `localhost` as in Chromium when the
    server is on this computer.
  - The two places of the server have one whole list each, and the tab is never without either.
  - What is left. WebKit follows a redirect of a synchronous `XMLHttpRequest` without asking the rules
    (`NetworkLoadChecker.cpp` asks them for pings only). So a public page can send requests that way, also to
    `localhost`, and read an answer if the device lets every site read it. Nothing in WebKit switches that off, and its own
    `LocalNetworkAccess` does nothing yet (tried on 2.50).
  - A rule sees the name and not the address it leads to, so a public name that leads into the network gets through
    (Chromium looks at the address). The page in the address field counts, so a public frame inside a page of there may ask, and an
    empty window that such a page opens may not. A page can send the whole tab there, as in Chromium. WebRTC is not
    covered. Not tried: a video in parts (HLS) on a Mac, whose parts the system may fetch past the rules.
- The page is not trusted. Lines from the engine have a length, a number of tabs, news and downloads
  that is kept to; an address is `http`, `https` or `about:blank`; a window opens only after a press; camera,
  microphone, place and notifications are refused. A download goes into a folder of this run, under a
  number and not the page's name, 1 GB at most, and to where the person saves it only when they press "Save".
- After a load that failed WebKit is at the page before. The tab stays where it failed: every place
  carries the number of the load it is of.
- No website without a sandbox, on Linux. Whether there is one only a trial tells: the programs can be there and the system
  refuse them (Ubuntu since 24.04, by AppArmor), and in some containers WebKit leaves the sandbox out and says nothing. So
  `web-linux/box.c` runs a page of ours in one, and looks whether the process that has it is in a space of processes of its own and
  has a filter for its calls. Once a run of the app, when the setting is on or a tab needs it, on a thread of its own
  (`display/src/boxed.rs`); it takes half a second. Tabs opened meanwhile wait (`waits_for_engine`), and the server hears of this
  app only after it. The program for tabs asks for the sandbox always and ends without it; the person's variable that switches it off is taken away.
  - Without one new tabs are the server's. Why, and what to do, stands under the setting, in a tab from before, and
    once in a message (`browserOnThisComputerTold`). "Check again" tries it anew. The page of such a tab waits with its address
    (`Page::starts`), which the server goes on hearing. The reason names the system only when `bwrap` alone is refused too.
  - An HTML file is the same, since its script can send the page to a website (`decide`): without a sandbox the app draws it
    itself (`engine_runs_files`), and a line under it says so, with why and what to do behind a button. When one works the page moves to the engine by itself.
  - An MCP app has no other place to run, so it runs without one (`bare` in `main.c`), and a line under it says so, in full screen
    a word in its title. It waits for the trial. Once a sandbox works, "Start it again" puts it in one; not by itself, as
    that would lose what the app holds. Its title line says it too, since the app says itself how tall it is.
  - The trial can be long ago, and in some containers (`/run/.containerenv`) WebKit leaves the sandbox out in one program and not
    in another. So each program looks for itself before its first page (`needs_box`) and ends where there is none, or where that
    takes 20 seconds (`asks_for_box`). The app then says that the sandbox did not start, and has it tried anew: by itself where
    new tabs run here (`tend_engine`), else with the next press (`not_started` in `web_engine/linux.rs`).
    Tabs that run go on meanwhile, those of agents too (`has_tried_tabs`). If the answer is "no" then, those of the server on
    this computer go to its browser, since no new one could start here; a tab of another server runs on (`has_page_here`).
  - A trial in a container needs `docker run --privileged` and a `bwrap` that is setuid or run as root. In the images of
    before without `xdg-dbus-proxy` tabs ran with no sandbox.
- Light or dark counts for all tabs of a profile on Linux: GTK has one setting for the process.
- On a Mac the page's view has the keyboard, not the window. A key with ⌘ or Ctrl is handed to the window
  first (`View::offers`): a shortcut that works on a page runs, ⌘W, ⌘N, ⌘J and ⌥⌘B are the app's, and what is left
  goes to the page. ⌘Q, ⌘H, ⌘M and ⌘, are the menu bar's before all, ⌘C, ⌘V and the like the page's.
  What the page leaves comes back through WebKit; ⌘C, ⌘V, ⌘X, ⌘A and ⌘Z are then done by `View::edits`. It came back
  only since `noop:` of the view goes past Rune's: WebKit asks the views above whether one of them has a use for a
  chord, and Rune's says yes to all. Each tab has an undo list of its own.
- The keyboard goes from a page to what it asks and back (`Main::keyboard_here`). Anywhere in the tab, and when it
  is nowhere, the keys are the browser's (`previewFocus`): ⌘L is the address. In the message field ⌘L is the
  thread's linked items, as upstream has it.
- WebKit on a Mac says whether words were found and not how often, so the find bar has no number, and it does not
  say which kinds of files a page wants.
- `NSAllowsArbitraryLoadsInWebContent` in the app's `Info.plist` lets web views, and nothing else, open sites
  without https.
- While the page asks something, keys do not go to it: they would come out in the page after the
  answer. The question has the keyboard where the page had it.
- Over the chat the page is laid out anew at the player's width; the server's tab is drawn smaller.
- A size of a device's is reached by zoom where the panel has less room, so a page can measure a
  point more than was asked (1281 for 1280).
- On Linux GTK ends the program, and all tabs with it, when it gets no memory for a window, and the page chooses
  how large a tooltip, a list of choices, what a form says is wrong and the picture of what is dragged are. So each of them
  is at most 2048 points a side (`cut_kind` in `web-linux/main.c`, for files and MCP apps too) and the rest is cut off; a tooltip
  and what a form says have at most 4096 letters, since GTK lays out more for seconds (not the tooltip of a choice in a list, which GTK sets itself). A picture longer than 32767 pixels is none for
  cairo, and the engine does not look: `cairo_surface_set_device_offset` is ours. A tooltip taller than the tab is not seen.
- `web-linux/try-tabs <program>` does in tabs what a person does, and needs no screen; `tabs-door.py` is the
  door, the server's page and this computer's port, which must hear nothing. On a Mac
  `scripts/mac-run <app> <server> <folder> tab` does so in the app itself, with keys and presses.
- The sizes of phones have no touch, as in the server's tab. On Linux a person drags a thing of the page (`draggable`, a word, a link)
  within that page only (`display/src/drag.rs`): nothing goes to another tab or another program, and nothing comes from one. The display
  sends "entered" and the first motion together: after a drop WebKitGTK takes the next drag for the last one when it hears of the first
  alone, and asks the page nothing. The other place is told only of words, HTML and what a page set itself (`CARRIED`): WebKitGTK before
  2.50.3 gives a page the real file that a dragged list of links names (CVE-2025-13947). So a dropped link has its words and no `text/uri-list`.
  The request to begin a drag names no tab, so `tabs.c` calls off one whose page answered after the person let go. It has a find bar, sound and the system's scrolling.

**An agent in a tab on this computer.** With the server on this computer the app is to it what
upstream's desktop app is to its server, and new tabs are the server's own (`runtime: "server"`): the person
and the agent have the same page, with the profile's sign-ins, and nobody is asked. The page of a server elsewhere is
never an agent's; its agents have that server's Chromium, as upstream.

- `client/src/browser/host.rs` finds the server's socket in the state directory this app knows itself, looks
  that the server in it is the one it is signed in to, and holds the line. An order is for one tab; one for
  a tab that this app did not say it has is dropped.
- The server speaks Chromium's DevTools protocol. `browser/driver.rs` turns what the server uses of it into a
  dozen things an engine can do (`Order`) and what the engine says back into its events; anything
  else is answered with an error. `driver/page.js` does in each frame what is done in a page, in a script world that the page does
  not reach. A page has one question to the app open at all times, and its answer is what to do next: neither
  engine lets the app call into a frame it chooses.
- An agent's own script runs in the page's world as the body of a function, since a page may forbid making code of words
  (CSP). So `let` and `const` at its top are gone with the next call.
- A script that does not end is ended by ending the page's process, and the page is loaded again.
- An unseen tab that is worked in goes on being drawn, and for a minute after: on Linux its window stays mapped, on
  a Mac the page moves into a window of its own far from every screen (`vendor/wry/src/wkwebview/drive.rs`), which claims to have the keyboard:
  WebKit gives no page of another window the movements of the pointer. A tab nobody has seen is 1280 by 800.
- The list of a `<select>` that an agent opens is closed at once: on a Mac it holds the whole app, and closing it as
  AppKit says that it opens makes that for ever (tried on macOS 15 and 26), so it is done a moment later. It may be seen to blink.
- A page that did not load is none for an agent: below what the app says of it is still the one before.
- Where a Mac always shows its scroll bars, WebKit takes theirs (15 points) from the width a media query sees, but not from
  `innerWidth`; Chromium takes it from neither. So a page of 900 points that scrolls has the layout of 885 (tried on macOS 15).
- What is told to the server's socket names the server's own address, as a session that is bound to the device's key proves
  it. What the account gave for a server never goes there.
- On a Mac a key that a page has no use for comes back to the app as a whole, which would type it into the message field, or
  take ⌘Q for the person's. A monitor takes out the agent's (tried on macOS 15 and 26). A field that an agent presses does not
  take the keyboard from where the person types.
- The person may press and type at any time. As in upstream's desktop app nobody "takes control": the only mark is the agent's pointer.
  It takes no press. On a Mac the page's own view draws it (`vendor/wry/src/wkwebview/mark.rs`): whatever Rune
  draws over a native view is cut out of it, for the eye and for the mouse, also what is `inert`.
- WebKit gives a service worker the rules of the page that came last, also when that page is gone. So on Linux the tabs
  nobody drives share one set of rules, and the set of each driven one stays and is kept up to date (`contents`).
- Still the server's Chromium: a tab while no app is connected, or with the switch off; the tabs of another computer's
  server; a tab the app did not take within ten seconds.
- A tab that such a page opens is one of the server's too, with the page that already runs. As in upstream's desktop app it
  is of no agent: the list of tabs names it, and any agent works in it. It stays behind what is shown when an agent's press or script
  opened it. A window of its own, as one to sign in is, is the person's alone, as there. It comes to
  the front of the page that opened it, whoever pressed: upstream's is a window of the system, which Electron opens before all others.
- Whether it is one Chromium tells by the words given to `window.open`, and WebKit tells the app only a part of them (not `popup`, not
  `scrollbars=yes`). So `console.js` stands before the page's `window.open` and `page.js` says "tab" to the engine right before the call where
  Chromium would open one. Without that word, or with WebKit's own for a window, it is the person's; links and forms need no word.
  With Shift it is a window whatever is opened: the engine remembers it of the last press, in any frame, until the next without (an
  agent's script is of no press once a second has gone by). The page has no way to say "tab": the two scripts share a node that stands in no document. The `open` of a frame made a moment ago is not
  known, so what it opens is the person's. `web-linux/windows.mjs` asks Chromium what it makes of 122
  texts, and `try-tabs` compares: the same, but for five that WebKit calls a window and Chromium a tab (`popup=0,width=300,height=200`).
- A frame of the same site that got hold of a new document before the scripts did could say "tab" for its own window. It gains
  nothing by it: it could have opened a tab. The same for a click with Shift that a page makes itself on a link in a shadow tree.
- On Linux a page's new tab has the scripts and the ways to the app of the page that opened it, whatever it is made with (since
  WebKitGTK 2.46), and a message does not say of which tab it is. So a frame that is not known is asked to load
  `talia-driver:<its name>`, which nobody else can guess, and WebKit says of a load which tab asks (`web-linux/drive.c`).
- A page that another opened and that can still reach it (`window.open`, not a plain link) shares a process with it, on Linux every such
  page. A script without an end in one stops them all. When an agent leaves that page its process is ended, and the others say "This page
  stopped." with a button that loads them again. In upstream's desktop app they go on: Chromium can end the script alone, WebKit cannot.
- Files, by upstream's rules (`driver/files.rs`): an agent gives a page any file of this computer by its whole path, and
  what such a tab downloads goes to the server as well, whoever began it: its folder is the one an agent reads. The person is
  offered it too, but not what began within five seconds after an agent did something in the page (`AGENT_INPUT_WINDOW_MS`). The
  engine tells of a download when it is over and how long it took. The server runs on this computer as the same person, so it
  reaches nothing through the app that it could not reach itself.
- A page's picker is the agent's only while one acts on the page (or a viewer elsewhere holds it); else the person picks, and the server
  does not hear of it. WebKit does not say which field a picker is for. So the engine's own is ended with nothing chosen, and WebKit sends the
  field its `cancel`: `page.js` takes that for the answer and keeps it from the page. A page cannot forge it (one that only passes through the field, from a dialog in it, does not count), so a frame cannot get the
  file that was meant for another. For a field that stands in no document `console.js` tells of each `click()` and `showPicker()`. Not found, and
  so ended without a word to the agent: a field in a closed shadow tree. `cancel` came with Safari 16.4.
- The files themselves go through `page.js` in parts of 3 MB, and the page holds them in memory: 512 MB at once at most, and no folders.
  Upstream's Chromium reads them from the disk, without a limit.
- Dragging (`driver/drags.rs`, `page.js`), as Chromium's `Input.setInterceptDrags` does it: what an agent carries never reaches the
  system, on either computer. The page's own `dragstart` is the engine's; after the page's listeners had it, it is prevented, and what
  it was to carry goes to the server, which sends enter, over and drop back; a page is told what is in it only at the drop. Those are events of a script, so `isTrusted` is false. A
  drag stays within its frame when it carries files, and words dropped into a field go in at its caret. A page that hides its `dragstart`
  (`stopImmediatePropagation`) has its drag called off: on Linux the engine calls the program's own `gtk_drag_begin_with_coordinates`
  (`drive.c`) in place of GTK's, which ended the program for a drag without a pointer over it; on a Mac the view begins no session.
- Recordings (`driver/films.rs`, `app/browser/films.rs`), by upstream's rules: an agent that may act in the tab begins and ends one, a
  second beginning answers with the first's time, the file is the thread's attachment of at most 50 MB, and closing the tab drops
  it. The person sees no sign of it, as in upstream. The pictures are the engine's of this one page (`Does::Frame`: WebKitGTK's surface,
  `takeSnapshot` on a Mac), so no other window, no screen, no permission and no sound; the agent's pointer and its
  presses are painted in. A picture has 1920x1080 points of colour at most, or the encoder does not keep up. A page nobody looks at is kept drawn meanwhile.
  A server that is put aside for another one is not listened to, so what an agent does in its tabs waits, a recording's end too.
- Not there yet: a viewer in a web browser or on a phone sees no picture of such a tab.

**The page over the chat** (`browser_float*`). A button beside the address, or
putting the panel away with a page in front, leaves it as a small player in the
conversation: moved by its dot, sized by its edges, docked back or closed. The
rules of its place are compared with the web app's (450 cases). The socket goes
over to the conversation's pane, so the picture stays; docking opens a new one.
The web app's setting that stops it floating on its own has no place here yet.

**Drawing on a page** (`browser_draw*`). The pencil beside the address takes the
page as it looks; lines and boxes are drawn on it, a comment is written, and "Add
to message" or "Send" puts a `preview-annotation` record, its chip and the
painted picture (`preview-annotation-<id>.png`) into the message. The web app
marks pages only in its desktop app, so the record is its own and the tools are
the drawing part: no picking of elements, no style changes, no voice, one colour.
The picture is the whole page as the panel showed it, not a crop. A drawing
stays with its thread's tab until it is added or thrown away, and goes into
the message of that thread's pane; the drawing's chip taken out of the
words leaves the picture among the attachments.

**Recording a page** (`client/src/browser_record.rs`, `video_writer.rs`,
`app/src/app/browser_record.rs`). The address row's round button records the
tab's pictures as they come from the server, at the device's frame rate (30 or
60 at most), and shows the time run; the movie goes into Downloads and the
message that says so offers "Add to chat" and "Copy path". A recording goes on
while its page is off the screen (the socket stays). The file is H.264
(Constrained Baseline) in MP4, written by `rusty_h264-encoder` 0.19.0
(BSD-2-Clause, pinned, the family of the decoder), encoded on a thread of its
own; what it cannot keep up with is left out. Ten seconds of 1280x800 at 30 are
about 1.1 MB standing and 1.5 MB scrolling text. A `<video>` of
chrome-headless-shell reads its size and length; no Mac has played one. Missing:
a movie that is open when the
program is killed is left unfinished; a movie above the attachment limit is not
offered as a path; no floating-page button to start one.

A tab in the app's own engine is recorded with the same button (`app/src/app/browser/films.rs`). The app asks the
engine for the page's pictures, once for an agent's recording and the person's of the same page, and the engine says
where the person's pointer is; a tab that agents may not work in still has no script of ours. While it is recorded the page is
drawn also where nobody looks, as one an agent works in. As in upstream's desktop app (`handleHumanInput`) the person
moves the page for 750 ms after their pointer did. A page that ended and is loaded again, and one whose tab a
server started anew names otherwise, are in the same movie. On a Mac the pictures have at most 1920x1080 pixels, and where
the pointer is, is looked for with each picture: a press shorter than that has no ring. No key is heard there, so none is
drawn if that setting is ever offered.

**Pointers, presses and keys in the movie** (`client/src/browser_record/input.rs`,
`app/src/browser_record_paint.rs`), as `RecordingCursor.ts`, `RecordingInput.ts` and
`recordingCompositor.ts`: your pointer and the agent's always, the ring at a press and
the pressed key where their settings are on. Held against that code by
`client/tests/upstream/recording_input.mjs`. **A key that writes is never shown** (a
letter, digit, sign, space, Alt or AltGr text): the web app's desktop window shows them
except in a password field, a frame or a custom element, and this app cannot know what
has the keyboard on the server's page. Not drawn: the agent's key presses (the server
tells a viewer only where its pointer goes) and a modifier pressed alone (not sent to
the page). The web app records no device screen with marks, and records none at all.

A device's screen is recorded the same way, from the button of its rail, out of
the pictures that are drawn (turned as shown); it is saved when no pane watches
the screen any more. Quitting, pairing and showing another server end every
recording first, waiting two seconds at most. A movie that takes longer is said once it
is there; quitting does not wait for it. What a server says of a movie goes along when it leaves the window
(`leave_all_recordings`): it is tied to a thread that is not seen then.

## Devices

A tab beside its thread: a new tab → Device, as the web app's `components/device`: the
setup, the list, and one device's screen with its buttons, in a flat frame.
`client/src/devices.rs` and `devices/` (what the server says, the words, the
input messages, the screen's sockets), `app/src/app/devices.rs`,
`app/src/devices_view.rs`; `testing/src/devices.py` is a stand-in device hub.

- Pictures: as in the web app, H.264 first. An iOS simulator and a pool's
  device from serve-sim's `stream.avcc` (`client/src/devices/avcc.rs`, held
  against the web app's demuxer), an Android emulator from serve-emu's input
  socket; both decoded on a thread of its own with `rusty_h264` (BSD-2-Clause,
  pinned: it is young). A simulator whose video is refused (409: WebRTC only) or
  unreadable has `stream.mjpeg`; an emulator or a pool has screenshots, one a
  second, with a line that says why. No WebRTC, so a simulator locked to it
  (an Expo Simulator always is) has screenshots only. None are taken while the
  window is behind others. A picture equal to the last one draws nothing. The
  colours are read as BT.601; a stream that says it is BT.709 is not heeded.
- The video, on a loaded 16-core x86 box, one thread: decoding takes 5 ms a
  picture at 720x1600 and 11 ms at 1080x2400, the colour conversion 5 to 11 ms
  more, so about 40 to 90 pictures a second and most of a core at a full 60.
  Pictures that are not drawn in time are left out. Baseline, main and high
  profile decode to the same pictures as ffmpeg's; 10 bits are refused (and the
  app says so and takes screenshots). Pictures are shown in the order they
  arrive, so a stream with B-frames would jitter; a live encoder has none.
- Keys as the web app's `sendKey`: a simulator gets the key's place on the
  keyboard (its own layout says what that types) with Control, Shift, Alt and,
  for R only, ⌘ around it; an emulator gets keycodes and text. Ctrl+V and
  Shift+Insert paste. Not done: a modifier held alone or a key held down (each
  press goes down and up at once).
- An emulator takes what an input method composes (`App::on_ime`, on only while
  its screen has the keyboard, with what is being composed shown under it). A
  simulator takes key places only, so no input method runs for it; a dead key
  is sent as its place (`input::dead_key`), and the simulator composes. The web
  app's screen has no input method at all.
- No sound: the server passes video only (the hub's proxy has no path for audio
  and the web app's WebRTC offer is video only).
- Panes that show the same device share one stream and one picture.
- Only the tabs that are shown watch. A device that an agent opens gets a tab; a
  tab you closed stays closed.
- Tried only against made-up pictures: the iOS stream and turning it, Simlock
  and EAS hosts.
- The tools beside the picture (`client/src/devices/tools.rs` and `hub.rs`,
  `app/src/app/devices_tools.rs`, `app/src/devices_tools_view.rs`): rotate, light
  and dark, text size, and the Tools panel (app, appearance and accessibility
  switches, location, permissions, iOS push and event log, the app in front,
  element frames over the screen). The choices and the hub's words are held
  against the web app's code under Node. iOS was tried with made-up data only;
  element frames with the scripted emulator; two panes showing tools not at all.
- Folding (`app/src/app/devices_fold.rs`, `devices_fold_view.rs`,
  `client/src/devices/fold.rs` and `duo.rs`). An Android emulator that says it
  folds has Fold and Unfold in the rail; the hinge is read through the server's
  proxy while its screen is shown and again when the screen's size changes. An
  iPhone Duo has closed, half open, open, laptop and tent, sent one command at a
  time as the web app's `createDuoControl`. The web app has the Duo's buttons
  only in its 3D view; here they are in the flat one. Its picture is the screen
  the device names as shown, which touches go to. The two panels' own feeds are
  used only by the 3D model, so the halves are not drawn side by side. Both were
  tried only with scripted stand-ins.
- The floating player is the browser's (`client/src/browser_float.rs` takes the
  shape of what it shows): "Float device over chat" in the rail's menu, and the
  list's "Float over chat" switch for a device that is opened (kept among this
  computer's preferences, under the web app's key). A thread has one player, a page or a
  device, and a device floats only while the panel shows none.
- A host whose tools are installing, starting or failed has a box over the
  panel and in the setup (`DeviceHostUpdates`), with Retry where the server
  offers it.
- A device's tab is renamed by a double press or its menu's "Rename"
  (`app/devices_rename.rs`); an empty name gives the device's own again.
- Missing: the 3D view.
- Left of the video's row, none of it begun:
  - Recording: no record button was found in the web app's device views, so
    check what it offers for a device before building (`browserRecording.ts`
    records preview tabs with the browser's `MediaRecorder`). If it is wanted,
    the writer proposed, not tried: MP4 around the H.264 units the device
    already sends (a small muxer of our own or the `mp4` crate), with no second
    encoding; screenshots and MJPEG could not be recorded that way, so no button
    there.
  - The 3D view (`DevicePhoneViewport.tsx`, `models/*.glb`): not wanted for now;
    Rune draws no 3D.
  - Measure a real simulator and emulator; WebRTC is not spoken.

## The frame around it

`look.rs` has the web app's colours, taken from its pictures; `sidebar.rs` its
list (order, the shelves "Working" and "Settled", cards); `panel.rs` the card
on the right (where the thread runs, its changed lines, the filled context).

- Claude's filled context is in the provider turns' `tokenUsage`; the provider
  thread's `contextUsage` is only the fallback.
- The list is not ordered by the last message: see `client/src/shell.rs`.
- The model button has the web app's short name (`client/src/model_names.rs`,
  recorded from its own code by `client/tests/upstream/model-names.mjs`).
- The comparison reads no fill from the web for some elements (the approval
  card, for one): sample the picture there.

## What runs beside a thread

`client/src/background.rs` has what the web app derives from the thread and
says of it; `app/src/background_view.rs` draws the lines in the pill over the message field
with their details and the one Stop (`thread.stop`; there is no stop for one
task).

- What only the user can do is `client/src/background/action.rs` (what is read of the
  agent's words, and what is left out), `app/src/app/to_do.rs` and
  `app/src/action_view.rs`. For the pill it is one more question (request
  `to-do:<thread>:<task>`): it stands in the ring of `pill_asks.rs`, last, and its
  field, files, keys, dictation and draft are those of an answer. A question or an
  approval goes in front of it unless its answer has been begun; one that was gone to by
  hand stays in front of those that waited then. Closed, it makes way
  for them also then. All else that runs
  is folded under it. What is written goes as `About: <action>` and the words, a
  plain message with no `doneTaskIds`: any server takes it, and the mark stays the
  agent's to take down. The card says that it went (`Told`) until the task is marked
  anew. A message that does not arrive puts its words back into that field. Marked
  anew while one writes, the words stay and a press on its way is not heard.
  Side chats and subagents have no pill, and so no card: their own field is there.
  Until the server's list and the thread are here (a restart), what is written about a
  thing that is not in the list is kept (`knows_to_do`). The half answer says which tasks
  waited for it (`waited`, on the disk too): the words stay when one of them ends. An event of the server leaves
  out since when a task is marked, its lists have it: `background::stamp` puts it back,
  else each turn of the agent would look like a new mark.
- "Done" (`Main::say_done`) is a message of its own: it takes along what is written
  on the card, and nothing out of the message's field. It hides the mark by its task and time (`Done` in
  `app/src/app/background.rs`), so one set anew shows. A server that does not know
  `doneTaskIds` leaves the mark to the agent: it is shown again if it is still there
  when the turn with the message is over. The sidebar shows what the server says.
  While a turn runs the thread's row has no list of tasks (`background` is None): that
  neither ends a `Done` nor may be read as "nothing waits".
- The sidebar's row names the tasks only when no run is live; while one is, they
  are derived from the thread's turn items, as the web app does it.
- A backgrounded Claude command's item is "completed", so it prints nothing
  here. Live output was tried with a stand-in scene only.
- Several ending at once reach the web app's pattern as one, and read
  `Background task finished: X" and monitor "Y`. Upstream does the same.
- "Force stop" was tried with a stand-in only: the server closes and then kills
  a CLI that ignores Stop, so the fake one cannot be left unanswered. It is
  offered without asking for the server's `threadForceStop`.
- An ended command opens to its output only when the message that woke the
  agent carries it (codex), as in the web app.
- A command's words are coloured (`printed::shell_words`), in its open row and
  here. A script handed to another program has its own language's colours: every
  program the web app's `embeddedScripts` knows (shells, fish, Python, Node, Bun,
  Deno, Ruby, Perl, AppleScript and JXA, PowerShell, psql, mysql, sqlite3,
  duckdb), as an argument, a heredoc or `<<<`, also in double quotes with `\`,
  and a file written through `cat` or `tee`, by its ending
  (`client/src/inline_scripts.rs`, compared with the web app's own code,
  `client/tests/upstream/inline-scripts.mjs`). The commands inside `$(…)`, `<(…)`,
  `>(…)`, backticks, `$((…))`, `${…}` and unquoted heredocs have their scripts
  too. The web app parses the shell; this reads words, quotes, substitutions,
  redirections and heredocs. It does not notice most syntax errors, at which the
  web app colours no script; an unfinished quote, substitution or heredoc it does.
  `$(echo case)` it reads, where the web app's parser fails and colours nothing.
  A command over 256 KiB keeps the shell's colours, and so does one nested over
  256 substitutions deep (the web app has no limit of length). AsciiDoc, Imba, Marko and reStructuredText files written by a command
  have no colours here. A PowerShell command (told only by how it starts) has no scripts
  looked for, as in the web app. The row that tells of an ended subagent has
  "Open subagent" (`events_view::woken`).

- A subagent's row says its model and effort, and more under the pointer
  (`client/src/thread/agent_model.rs`, compared with the web app's code,
  `client/tests/upstream/agent-model.mjs`). Missing there: the speed icon. A
  provider switched off since has no lists here, so its subagent's model is
  named from the slug.
- An approval or a question of a subagent or side chat under a thread is answered in the pill of
  that thread too (`app/src/app/children.rs`, `client/src/shell/asking.rs`); a line under the
  subagent's row, else at the end, says that an approval waits. Missing: those of tasks delegated to
  a linked machine here.
- A subagent or side chat opened from the conversation (its row, card or wake
  line, the lineage card, the background tray) comes up beside the thread, as
  a tab of its panel (`Main::open_related`); with Cmd or Ctrl down, by a middle
  press on the subagent's row, or by "Open in main view" in the tab, in its
  place. "Open subagents and side chats in" (Settings, Chat) set to "Main
  view" turns a click and the key round. The row of a subagent is marked as
  selected while its tab is in sight. A subagent's tab
  (`forks_view/side/agent.rs`) has its state, elapsed time, message field or,
  for one of the agent's own program, the read-only bar, and a stop: "Stop
  entire workflow" for a running workflow of Claude's, else "Stop subagent"
  where one can be stopped by itself (`resolveSubagentStopTarget`). The stop of
  a provider's own subagent or workflow was not tried against a real agent.
- The panel's "Subagents" (its "+" list, letter A) has every subagent the
  thread started, the working ones first, those a subagent started under it:
  state at the provider's sign and in words where the time does not say it,
  time, one line of what came of it, stop, "Open in main view", how long ago one
  that is not at work changed, and a footer of counts. A row opens the
  subagent's tab, which leads back ("Back to subagents"). Its rows are
  `thread/panel.rs` in the client, held against the web app's own functions on
  400 made-up threads and 200 with workflows (`tests/upstream/subagents_panel.mjs`).
  The second line of a row has the model (also of one without a thread), the
  thread's branch where it is not the one above (cut at the end, where the web
  app cuts the middle), and the preview; a record that says nothing gives way to
  the thread's last message, and a later run of its thread to that run's times.
  A dot says that the subagent has a tab beside this thread.
  Under the pointer: the web app's card, as lines. A side chat's tab has no way
  back, as in the web app.
- A workflow's row there folds: phases with how many agents are done and how
  long, the agents with time, "Cached" or state, what each was told or came to,
  and under an agent the subagents it started. It starts open if the workflow is
  at work when first seen, and stays as it is. The card's "Workflows of this
  thread" has the same phases and agents, and its agents open beside.
  talia's server sends no `latestVisibleMessage`, so that preview shows only
  with other servers.
- A task sent to a linked machine has its row, here and in the conversation,
  with "on <machine>". Where this app is paired with that machine, its title and
  whether it is at work (again, after it came back) are what that machine says,
  and a press shows the thread there. Neither app has a stop on such a row.
- A thread on a machine only the shown server is linked to (the row, the panel's
  row, "Open on …" on a moved thread, a thread link) is read through that server
  in a tab (`app/linked.rs`, `linked_view.rs`): it streams, older turns load at
  the top, long items are asked whole (`peerLinks.threadItem`), and nothing can
  be sent. Every id of it is under machine and thread (`linked~…`), so it is
  never taken for a thread here; its pictures and files are not fetched.
  "Connect to interact" asks for a pairing (`peerLinks.pairClient`), pairs with
  the first address that answers as that machine and opens the thread there;
  else it opens the pairing screen with the address filled in, or says why it
  cannot. A saved address is replaced only on the person's word.
  Over a way to the shown server that nothing encrypts (`Keys::is_plain`) the client takes the
  addresses and the code out of the answer (`linked::withhold`): no address is asked, the thread's
  card says why, and the person enters a code of their own. The web app pairs over every way.
- The open thread that moved is followed by itself (`follow_moved`): to the
  machine where this app is connected to it, and on a machine it is not paired
  with into the view above, where the pairing is tried once. Switching back
  to that machine shows the copy that was left, with "Open on …"; choosing the
  thread again follows again. Closing the tab it went on in shows that copy
  too: a thread that is in front only because another tab closed is not
  followed (`one_row::Came`), or that tab would come back each time. A paired
  machine that does not answer is not followed (the web app shows it over the
  link).
- Not built: the web app's full-window form of the linked view (`/linked/…`,
  "Open subagents and side chats in: Main view", "Open in main view").
- A dot in a row says that the subagent has a tab beside this thread.
- A workspace's usage limit offers "Copy request for admin" under the
  conversation (`banners_view.rs`).

## Threads in the list

`app/src/app/threads.rs` and `threads/`, `client/src/threads/`,
`app/src/row_menu.rs`, `delete_dialog.rs`, `setup_card.rs`.

- Another page stands at once in its pane, whichever way led to it (`app/page_turns.rs`), as in the web app. Rune fades by itself what a press
  puts in and takes out, for a third of a second; what has another page than the window has is told to land. Rune may draw several times for
  one press and keeps the last drawing, so what the window has is noted by an element that is mounted with it, never while drawing. The
  palette and the menus keep their own fade over it. A pane that comes beside another, goes, or gets another place or size lands at once too,
  unless "Panel animations" has a time. A thread that still loads, and a tab beside a conversation that does not say itself that it loads
  (`says_that_it_loads`) and is opened for the first time or again after it was closed, has the page before it fading as Rune does it: its
  pane would else be blank until the server has answered. So has such a thread in a new pane that took the place or the room of another, as where one
  pane fills the window, also when that one stays beside it with a page of the new thread. For the same reason a side panel that goes because
  one goes to a thread that still loads slides away, also at a time of zero. In a narrower pane the message at the top edge stays, not the line inside it: in the middle of a long answer the
  words above it take more lines, and push it down. Rune holds rows, as the web app's list does. The settings and the usage are in a place of their own (`covers`), which stays and has no
  size while it is empty: only so can they go at once. Left for a thread that still loads, they fade.
- What comes a frame after its page is not held by that, and fades if a key is let go or the pointer moves in that frame. So what
  belongs to the page says itself that it stands: a picture and its box, the marks beside a long conversation, what a thread asks in
  the pill (`media::stands`, `Surface::belongs_to`). With the server elsewhere a thread's pictures, opened again, took 160 ms to be
  seen whole for this alone: they were drawn after 44.
- A new thread is launched with its first message
  (`orchestration.launchThread`), in the project's folder or a new worktree,
  whose setup is shown above the answer.
- A launch and a message's steps are sent again after a broken connection, with
  the same ids, for a minute by the wall clock. A launch without an answer then
  gives its words back and is said to be unknown; so is a message whose last
  step had gone. A read whose answer changes something (before a deletion,
  before a branch is checked out) is asked once.
- The access chosen in the field goes with the next message and stays chosen until
  the thread's row has it. A model or effort of the thread's own account is the
  thread's at once (`thread.model-selection.set`, `field.rs`: `Save`), so every
  window sees it; the choice then gives way to the row once the list is as far as the
  answer's place, and a change made in another window shows. One that was not saved is
  said and goes with the next message, as does a model of another account. Every
  message names its model, as the web app's do: a queued one that names none would
  run on what is chosen after it.
- A thread's model that its account no longer lists is replaced by the account's default
  (`Catalog::taken`), with the old one's options as far as that model has them: shown, and sent
  with the next message. Codex, OpenCode and the others that find their models while they run
  keep it, and so does an account that lists nothing.
- In the place of an account that the machine no longer has, or that is turned off, stands
  another (`account::taken`, refurnish's `resolveComposerProviderSelection`): the project's own,
  else one of the same program, else any; its model is the same if it lists that one, else its
  default (`Catalog::moved`). The server hands the conversation over, as after a pick by hand. A
  thread that cannot be handed over (`Origins::hands_over`: it works and has no session, or its
  agent cannot) takes only one of its own program, and of the same session group where the old one
  is still listed. Where there is none nothing is replaced, and the server refuses the message;
  refurnish blocks its send button there.
- Right-click on a row, or the Menu key on one: pin, snooze or wake, settle,
  mark unread, rename, regenerate title, copy link, copy other (thread id,
  branch, path), archive, delete. On the pointer's arrival a row has buttons:
  "Snooze thread" and "Settle" on a card, "Un-settle thread" and "Wake thread
  now" on a shelf.
- A shelf (Working, Snoozed, Settled), a group and a project's folder are open only where a person
  opened them: opening a thread opens none of them, and closed each shows the open thread's row and
  no other, as in the web app (`app/selected_place.rs`). How they were left is kept over a start.
- The shelves are the end of the one list (`sidebar.rs`): they come after its last card and scroll
  with it, and stand at the foot while the list is short. Opened, one is scrolled to; so is a thread
  when it is opened, unless the pointer is on its row (`App::reveal_row`, `App::show_shelf`). When
  the open thread goes to another section, as with each message that is sent, the list stays where
  it is, and so it does for the first message of a new thread (`pendingInPlace` in the web app).
- Snoozed threads have a shelf; the window wakes them when their time comes,
  which the server does not tell. "Custom…" takes a length, or a day and a time
  typed as `YYYY-MM-DD` and `HH:MM` (the web app has a calendar).
- "Copy link" copies `{server}/threads/{environment}/{thread}`, the form the web
  app takes back as a link to the thread; the web app copies the same path under
  its hosted address.
- A thread whose subagent or side chat asks is not held by its snooze and
  cannot be snoozed, for as long as it asks (`threadRaisedHandWhileSnoozed`).
- The Active list goes by each thread's key, the user's (`activeOrderKey`) or
  one made of the time it returned, and `shell::order::move_to` says what a move
  writes; both compared with the web app's code (`client/tests/upstream/`
  `merged.mjs`, `order.mjs`). A card is dragged to another place
  (`app/src/app/drag.rs`, `shell::order::drop_at`): among the active or the
  pinned threads of every server, and from one block to the other, which pins or
  unpins it. A line shows where it goes; the list reads so at once (`Held`) and
  goes back with a message if a server refuses. As in the web app no other move
  is made until the servers have it. Without the Working section what runs is dragged too:
  `shell::unshelved` gives each row the section and the key it has in that list. It is the
  same drag that adds the thread to a message field (row 50) or opens it beside another (J6),
  so a ghost of the row follows the pointer and the list takes the drop only over one of its
  cards, or in the empty space between the last one and the shelves (not above the list).
  There it lands below the last card, also one from a shelf, and below a closed group that
  ends the list: it joins no group there, and leaves its own unless that is the last one. A
  row from a shelf whose group is not the last is not taken there, as it keeps its group.
  Rows also go to and from the shelves, and into groups ("Thread groups" below). A row that
  scrolls out of the list while dragged keeps the place it had.
- A thread that stops working returns to the list as of when the app saw it,
  where the server dates nothing (it stops to ask), and one that merely stops is
  kept on the "Working" shelf for two seconds more (`client/src/shell/returns.rs`,
  compared with the web app's code: `returns.mjs`). Both are in memory only, as
  there: after a restart of the app the list goes by the server's dates.
- A row's word, the time it counts, whether the row steps back and whether it
  is on the "Working" shelf: `client/src/glance.rs`, compared with the web
  app's own code (`client/tests/upstream/glance.mjs`, scenes `states*`). The
  status itself is `alerts::list_status`, which the notifications use too: keep
  one. The word is not stored in the row, because it depends on the connection
  and on what a subagent asks (`glance::shown` at drawing time).
- A settled thread stays settled while its subagent asks, as in the web app.
  Its short row says so to a screen reader, and keeps a bright title for a
  question, not for an approval (the web app's rule).
- A row's marks, where the web app's default layout has them: a running
  terminal, the subagents, the pull request (state colour, number, stack) and
  the linked issues. Which pull request: `client/src/glance/marks.rs`, the
  same cases. A press opens the thread with the terminal or the pull request's
  page; where the badge stands for several, and on the issues, with the
  "Linked items" panel. `app/src/app/glance.rs` asks what nobody else
  does: `pullRequests.summary` every minute for a pull request known only from
  the branch, until it is merged (of closed shelves only the open thread's row is
  asked about). The worktree is not on the row
  by default there either: only in its hover card. A press on a mark of a row of
  another server shows that server.
- Where linked issues stand (`app/src/app/issue_watch.rs`): whatever draws an
  issue says so while it draws (`Main::sees_issue`), and one read serves the
  row, its card, the details card, "Linked items", the tabs and the open page.
  As in the web app an issue is read when it comes on the screen, or the window
  comes back, and what is known is 30 s old. Unlike there, one that stays in
  sight is read again: each minute while open, every ten minutes when closed,
  but only from a server that reads many in one request (`issues.summaries`, 64
  keys of one tracker project: `gitLabIssueSummaries`, and talia's own
  `gitHubIssueSummaries`). When one is due the others of its project in sight go
  along, so a repository costs at most 60 requests an hour, however many issues.
  Without that capability each is read whole and there is no clock. Rows beyond
  the list's edge, a hidden window, a lost connection and an app without a key or
  the pointer for six minutes (`app/src/app/in_use.rs`, the web app's
  `useLiveRefresh.ts`) ask nothing; the next key counts as coming back.
  Until the server's configuration is heard, issues of GitLab and GitHub wait. A
  tracker that refused for too many requests is left alone until the time it
  named; after another failure the wait is 1, 2, 4 ... 10 minutes. One without an
  answer too, and at once on a new connection. Where many are read together, a
  whole read that failed sets no such wait. The last state stays meanwhile, and
  an answer with an older `updatedAt` never replaces a newer one. A page or a
  details card whose issue changed is read whole again, once. A failure of a
  read nobody asked for is not said. `tests/it/issue_watch.rs`;
  `tests/it/served.rs` holds GitLab's, the hover card and the
  screen reader's turn against talia's own server.
- "Waiting to sync" (`client/src/threads/outbox.rs`, `app/src/app/outbox.rs`;
  upstream `threadTriageOutboxStore`): only settle and snooze wait, and only when the
  command never went out for want of a connection. One per thread, kept per
  server in `queued.json`, sent once with its first command id when the list is
  live, dropped unsent if the thread changed, and Undo takes it back without a
  word to the server. The row says "Pending".
- A press on an action of the list shows at once (`client/src/shell/ahead.rs`,
  `app/src/app/outbox.rs`; not in the web app, which waits for the server's list
  except after a drag): settle, snooze, pin, their ways back, archive, rename,
  mark unread and a group. What is drawn is the server's list with the commands
  that were sent done to it, as `crates/talia-cmd-thread/src/updates.rs` does
  them: change one, change the other. The answer names the command's place in the
  server's log, and the list as far as that place ends it, so older news takes
  nothing back and newer news always counts. A refusal ends it at once. Only on a
  connected server whose own list is there; otherwise settle and snooze wait as
  above and the others fail as before. `Main::server_shell` is the list without
  it: what must go by what the server has said (a drag's own preview, the
  replay of what waited) reads that one. What a row guesses is told to no server:
  a time of this computer is left out of an undo, and a row let go while a press
  that gives a row another place is on its way is shown there at once, but planned
  again and told after the answer (`drag::Waiting`; not if the row itself was pressed
  since, or its own press was refused). What the server is known to refuse
  (a settle that would end work in the background) is not shown first. Many at once
  are one change of the list (`Main::gather`). Not ahead of the answer: un-archive,
  deletion, a start, access, settings of the server and projects, and going on
  from the open thread that was put away.
- A card, of a thread or a draft, names its server with the icon of its kind of
  machine: what the user chose for it, else what it found (`Config::machine`).
  Until its configuration is heard it is a server.
  Missing: another server's drafts (only the shown server's are listed).
- The hover card (`app/glance/card.rs`, `glance_card_view.rs`; upstream
  `SidebarThreadTooltip`): a row under a resting pointer (600 ms, at once within
  400 ms of the last) says title, project, machine, branch, worktree, the note of
  a heavy agent on a short machine, another branch checked out, model and
  account, what it was handed off from, running terminals, the last error, and
  its pull requests, stacks
  framed. The badges of pull requests and issues have cards of their own, whose
  lines open them. Eight lines at most. Where the web app reads each pull request
  live, the card takes the server's snapshot of the link. Missing: the card from
  the keyboard's focus.
- The row layout (`client/src/row_layout.rs`, recorded from the web app's own
  code; `row_layout_view.rs`): cards follow it, the lines of settled and snoozed
  threads hide what it hides, and a layout an agent set on a server is taken
  once. Settings, Appearance, "Sidebar thread rows": press an item for what can be
  done with it, where the web app drags. A title of two lines is measured, so a
  card grows with it. The editor draws the card being arranged and the web app's
  sample threads (`client/src/glance/preview.rs`, the same mixes by seed as
  upstream, with talia's own name in them; `row_samples_view.rs`), with
  "Multiple environments" and "Randomize". A draft's card is the same card with
  what a draft has (project, server, title), its Draft mark where the time would
  be (`draftCardLines`). The samples' right edge is dragged (208 to 352 points,
  from the list's width; arrow keys step 16, pressed twice it goes back; not
  kept), and the card being arranged follows. Unlike the web app, Escape during
  the drag gives the earlier width back, as with the app's other edges.
- A row's provider (`agent_sign::row_signs`, `SidebarProviderStack`): the sign
  of the instance's driver, faint under it what the thread was handed off from,
  and the tab of initials where another instance has the same sign or the account
  has a colour (the model picker's rule, `shouldShowInstanceBadge`). The hover
  card has the dot of the colour. The palette has no badge, as upstream's. The
  faint signs lie over one another without the web app's cut-out.
- Drafts (`app/src/app/threads/drafts.rs`, `drafts_view.rs`; the upstream file is
  `sidebar/SidebarDraftBlock.tsx`): a row for each new thread that something is
  written in, above the threads and not while searching; the latest begun first,
  and the open one says what it said when it was opened. A thread with words or
  attachments not sent has a pen, a tint and "Discard draft", unless it is the
  open one and no window covers its conversation. "New thread" takes only an
  empty one, so a written one stays. One that is not on the window then starts
  with the settings' model again, not with the one picked in it before
  (`Main::start_over`); a picked access stays.
  Discarding moves what was written into the offer of "Undo" at the sidebar's
  foot (`app/notices/undo.rs`, with `thread.undo`), where it lives as long as
  the offer: the files on disk go at the next write, so a quit in those seconds
  loses it, as a reload of the web app does. Undo refuses where something new
  was written since, and offers it again. No second store: `begun` (the order)
  is the one new field of `client/src/unsent.rs`.
  A kept one comes back before there is a connection: what it asks the server
  (the folder's branches and repositories) waits for one, and is asked then
  (`Main::follow_drafts`), as the web app's queries wait.
  As in the web app, discarding a thread's draft again drops its older offer,
  also one that was refused for new content: making room loses what it held.
  As there, another server does not show the offer, which runs out meanwhile.
  Missing: dropping files on a draft's row, its jump-hint label, unsent keys of
  a provider.
- Side chats, subagents and workflow steps are in no list
  (`Section::Unlisted`), except a workflow's step while it waits for an approval
  or an answer: for the others the parent's row says it. A deletion
  takes side chats and subagents along (`orchestration.getThreadFamily`, which
  does not name archived ones), and the question says so.
- The server's list leaves a subagent at rest out (`omitIdleSubagents`). The
  family of each open thread is read once for each list the server sends
  (`app/families.rs`), and its rows are held beside the list's. Until such a read
  is back, a subagent the list does not have is not said to be gone. A family
  is every thread of one root, so it serves the tabs beside and under an open
  thread too. A read that failed is not tried again before the next list.
- A worktree is removed only after its own question, and only if
  `orchestration.getWorktreeThreadIds` names nobody who stays, asked again
  after the thread is gone, and without force. The second press of a double
  click answers no question.
  Known difference: a worktree with a submodule that is checked out stays, and
  the server's reason is shown. The web app's question and the storage cleanup
  remove it when nothing in the submodule would be lost. The web app asks with
  `force: true`, at which an upstream server deletes the folder with all that is
  in it; nothing on the wire says whether a server is talia's, so this app never
  sends it.
- On the desktop, Return on a focused button does not press it unless it has
  `press_on_return`; the dialog's buttons do.
- A thread's tab has the thread's menu (a press on the shown title, or a right click on any thread's tab;
  `app/thread_menu.rs`, `thread_menu_view.rs`, `client/src/thread_menu.rs`; the order and conditions are
  `buildThreadActionMenuItems`): "New side chat", what is done with the tab, then new thread on its branch, pin,
  settle, snooze, rename, regenerate title, mark unread, "Move to project…" (`threads.moveWorkspace`, its own dialog),
  "Continue on another machine…", "Turn into project" (`projects.createFromThread`), "Auto-settle behavior"
  (`thread.auto-settle.set`), copy link and others, project settings, archive, delete. "Rename thread" writes over the
  title in the tab; a double click does not (nor does it in the web app's desktop). This field and the list's save when
  they are left, also for another window, with what is typed by then, as a browser's field does; the web app drops the
  edit when a press on a button left it, which is not copied. A row's menu gains "Move to
  project…" and "Turn into project" ("Organize" holds both). How a new title ended is said when the list says it
  (`lastTitleRegeneration`): "Title kept" or why it failed.
- Also there: "Find in thread" (the palette's "Find in current thread" too), "Add to group" and "Remove from
  group" (with groups to join, a list of them and "New group…"), and on the open thread's menu the user's own keys
  beside pin, settle and regenerate title. A session the server says may only read sees what changes something greyed,
  in this menu and a row's, with the reason as the entry's help (`ORCHESTRATION_OPERATE_DENIED_MESSAGE`). The server
  is asked what the session may do when a menu first opens. A side chat's tab has no menu entry for its find, which its key opens.
- "Share with guest…" (`client/src/guest_share.rs`, `app/src/app/guest_share.rs`, `guest_share_view.rs`; also in a
  row's menu and the palette) stands there while Labs has guest links on, no policy turns Connect off, and the session
  is known to have `access:write` and `orchestration:read`. The server says the link once: it is a `Secret` in the open
  dialog alone, masked as a pairing link, and the dialog cannot be closed while it is being made. This app has no
  header, so what the web app's header says of a share is a line under the tabs, for everybody who sees the thread;
  "Stop sharing", "Send" and "Dismiss" are there only with `orchestration:operate`. A share stays until somebody ends
  it, also expired. Whether a thread that no pane shows is shared is not known, and the dialog's words say so much.
  All words of a guest that reach the agent stand on the owner's screen, uncut: the text, the guest's name (the server
  puts it before the text), and the name and the type of each file, listed under the cards, which cut them. `Share::read`
  names the characters that are not drawn and turns long runs of empty lines and spaces into words that say so. A message
  whose beginning is out of sight at the end of the conversation, because it and what stands below it are taller than
  the pane, says so above its buttons. In a thread without rows the messages scroll as well (`thread::bare`). The buttons of a message that waits go by `keys::meant_here`: the next message comes up to where the last one was.
  While the switch is off the line says "Guest link paused", since the server keeps the share and only lets nobody in.
  Not as in the web app: the switch in Labs stays while signed out, because `talia tunnel` serves guests without an
  account and because off has to stay possible; "Sign in" stands under it.
- Not built: dismissing "Woke" from the clock button, the link to the settings of the listed times,
  and popping the thread out into a window of its own (`thread.popout`, a Labs feature of the web app's desktop): the
  app has no second window that shares its connections and drafts, and `thread.popout` does nothing. A new thread on a thread's
  branch: the web app copies `thread.branch` even for one in the project's folder, where the folder's checked-out
  branch wins on the screen (here as there).

- Not built: the toast for a new title that fails later (only a refused command
  is said), the link to the settings of
  the listed times, the menu's entries for groups and moving a thread.

Tidying the list (row 52): `client/src/tidy.rs`, `app/src/app/tidy.rs`,
`app/src/tidy_view.rs`.

- Several threads: Ctrl or Shift and a press, Escape ends it. A selected thread
  is a server and an id, and the selection is the window's (`app/tidy.rs`,
  `Window`); what is done goes to each row's own screen and failures are told
  together. Only rows of the list are counted, done to or deleted: those that are
  drawn, and those under a group's closed heading, as in the web app; not those of a
  closed shelf or folder. A tab's menu is never the several-menu. The menu is the web
  app's: unpin, snooze, settle, mark unread, regenerate titles, move to a group or out
  of it, delete; no pin and no archive there either. After a partial failure the
  group's window sends only what was refused. Unpin, titles and delete are off while a server of one of them
  is not reached. Deleting goes one thread after the other on each server,
  because each may ask about its worktree. The selection is recorded from the
  web app's own store (`client/tests/upstream/tidy.mjs`).
- The list is the one of every server (`one_list.rs`): a range goes by it as
  drawn (`tidy::drawn`, whose sections the sidebar draws with the same
  functions), the question names how many of which server, and a server that is
  away is named where its part fails. "Undo" is the one of `notices/undo.rs`:
  one press brings back all that was done at once, over every server, with one
  time for all of it, as the web app's one list does.
- What is told together (snooze, titles, deleting) has one line for each reason
  and server, names what was not sent because it had left the list, and ends
  what is open when a screen is replaced or its server removed. Rows that are
  being deleted are not counted. With "confirm thread delete" off, several go
  without the question.
- The list's width is dragged, kept in `list.json` and hidden when dragged far
  in; a double press on the edge takes the default. Settled threads come ten and
  then 25 at a time. A project is pinned in the filter's menu
  (`project.update`), where the server says `projectOrganization`.
- A folder dropped on the list goes the way of `talia <folder>` (`app/outside.rs`),
  so only a server of this machine takes it, any number one after the other. A
  file dropped on a row goes to that thread's message; elsewhere on the list it
  says why not.
- Filter by machine, at the foot of the projects menu, where more than one
  server is saved: a server that is filtered out has no threads or drafts in the
  list, no search results and no projects in the menu. Its choice of projects is
  dropped, "New thread" asks which project, and an empty list offers "Show all
  environments". Kept in `list.json` ("hidden").
- New titles asked for several are told once, when the last has ended: how
  many failed, or else how many were kept (`Tally`, fed by `titles_answered`).
- "Confirm thread unpinning" (off at first) asks before every way of unpinning,
  once for a selection; dragging out of the pinned block does not ask, as in the
  web app.
- Missing: ordering projects by hand (the web app has it only in its folder
  layout, which is not built). Dragging into an order is `drag.rs`.

The rest of the details card (audit row 65; `app/details_card.rs`, `details_card_view.rs`,
`client/details_card.rs`):

- The open thread's dev servers: opened in the browser panel or outside, stopped (no question first, as the web app),
  and their ports forwarded (`client/details_card/forward.rs`: it gives access to another machine; loopback only,
  this user's processes only, ends when stopped, signed out, removed, or with the app). A connection made while the server
  is away, or over a way that is dead without the app knowing yet, waits for the next one up to 10 s
  (`Keys::socket_when_connected`, also for the browser's `door.rs`). A 502 to 504, or one of Cloudflare's 520 to 530, says that the way is
  dead too (`Stop::is_of_the_way`). A program that hangs up before it has said anything is let go at once; what one has said still goes there.
  A forward that is being made can be stopped at its button and in the palette, and holds up no other. Every forward of every paired
  server is in the palette's "Forwarded ports" (`app/forwards.rs`), whether or not its dev server still runs.
- A browser opens only for the press that asked: a server put aside before its port listens opens nothing.
- What fills the context: the parts under "Context", closed at first.
- What the card shows and in what order (`client/details_card/items.rs`, the web app's two settings): a right click
  on the card lists the parts, and a part moves by the grip in its left margin (drag, or Space, the arrows, Space).
  The redesigned web app starts with "Git actions" hidden, so the push and options buttons show once chosen.
- The agent's latest task list (`client/details_card/tasks.rs`), where "Agent tasks" is chosen.
- The repositories the thread changed (`client/details_card/repositories.rs`, `app/commits/repositories.rs`,
  `git_actions/repositories.rs`): branch, changed lines, the change request's number; four and "Show more". With
  "Git actions" on the card, a row opens its own list of them: each runs in that repository's folder and nowhere
  else, the question about a default branch and the commit dialog name the repository, a branch made there is not
  the thread's. The status of each drawn row is followed, local only until its list is opened.
- "Automations" (`client/details_card/automations.rs`): the scheduled tasks whose runs go to the open thread,
  running first, then by next time; four and "Show more". A row opens the task's dialog on the settings page; run
  now and pause take `orchestration:operate`, one change at a time. The list is followed while the card has the
  section, so a thread on screen subscribes to the scheduled tasks. The gear is the sliders icon.
- "Machine load" (`client/details_card/load.rs`), once chosen: CPU, memory, disk, and disk I/O while work waits
  for it, coloured by the server's warnings (`hostPressure`, now asked for with the configuration). Asked every
  15 s while shown; also while the window is minimized, where the web app stops. Memory has the short form
  ("18.0 / 64.0 GB") where both have one unit; the web app picks by the room there is.
- Not verified: a forward between two real machines (tests forward to the test's own server without the question
  whose machine it is); the owner check of macOS; Windows has no owner check, as upstream.

The card's shell (`panel.rs`, refurnish's `ThreadDetailsBlocks.tsx` and `threadWorkspace.css`): one surface 280 wide,
no trays. A block says its kind (`panel.rs` `Kind`); neighbours of one kind share a group, a section is a group of its
own, and a line stands before every group but the first; a block that draws nothing belongs to none. Blocks are flat
children of the card, keyed `slot-<block>`, so that a press or the focus is kept when a group around one changes. The
grip stands in the 7 beside the rows, inside its block (a child outside its parent's box is not hit). A new section
takes `details_card_view::heading` and `section_body`. The branch's row and that of the changes are drawn from the
first drawing in any folder that is not known to be no repository, without name or numbers until git answers.

The session and week rows (`app/limits.rs`) come from `client/limits.rs` `details`, compared with the redesigned card's
own code (`tests/upstream/details_limits.mjs`, which reads that checkout): the thread's login alone, or the hubs it goes
through (pooled by `usage/pools.rs`), and no row where the server never reported limits. One provider with one account
and at most two windows has plain rows; else a row folds them, shut at first where there is a week, remembered per
server and login. "Set up" shows to a session that may allow the access: it opens the Usage page while that page's
question is open, and else the login's card in the settings, which has the switch. The time until the reset stands before the share ("↻ 2h 5m") where it cuts no name; the
web's row has it only in the tooltip. Not drawn: the fold's movement (`parts::fold` of fix/native-motion was not on `next`) and the context bar's tick
where the agent compacts by itself (the threshold is on the wire and not read).

The machine's row ends with the preferred editor's button and what opens the list of editors (`git_actions.rs`); where
the order parts "Open in" from the machine, it has a row of its own with the same chooser. No editor's own icon is
drawn (each would need its notice). An action row without an action reads "Add action" and keeps its chevron: the
folder's `t3.json` is read only when that list opens, so the card cannot know whether it offers any. The Changes row
draws no base: it is in the row's help and read out with the exact counts, which are shortened from 100,000 on
(`details_card::change_total`, compared with the card's own rule in `tests/upstream/details_totals.mjs`).
- "Other repositories..." under the list adds a tracked repository by hand, where the thread changes tracked folders
  in place and the session may read folders. Pins are the app's own, per thread, gone when it quits (the web app: when
  the page is reloaded). "Remove from this thread" drops the pin: no call, no file touched.
- A worktree thread whose folder is a task folder (`workspace.taskFolder`) lists that folder's worktrees, changed
  ones first, then what it changed inside the folder; never a pin or a repository outside it. "Other
  repositories..." asks `workspace.addTaskFolderRepository` once, with no question first, as the web app; the row says
  "Adding a worktree of ..." and a refusal is shown in the server's words. It needs `source-control:write`. The app
  removes no worktree. Where the task folder's project folder is no repository the card has no branch row, and it
  never offers "Initialize Git" there, on a project of several repositories or on a thread without a project
  (`Main::offers_git_init`, which the action asks too).
- The settings page has
  no row for the card's parts, the web app's has one. In the palette, a typed port is offered for the shown server only.

## The database

- A `.db`, `.sqlite` or `.sqlite3` file is read by the app from a copy in memory
  (`client/src/file_tools/sqlite.rs`); the server only serves its bytes. SQLite never opens the
  file, so a `-wal` file beside it is not read. The header of the copy says that it keeps no log:
  from memory, one that does cannot be opened.
- Counting is `count(*) WHERE +1`: without a condition it is one step of SQLite, which the check of
  the time does not interrupt.
- A `VIRTUAL` generated column is shown as `[generated]`, unlike upstream: what the file says how to
  make can take longer than any check, and a long chain of such columns takes more stack than a
  thread has.
- The check of the time runs between SQLite's steps only, so no step may run what the file wrote.
  Views are off, and every statement that names something of the file finds no virtual table
  (`SQLITE_PREPARE_NO_VTAB`): a schema can be made so that a listed "table" is either. A name that
  is not proper UTF-8 is never put into a statement.
- While it loads a schema, SQLite reads `sqlite_stat1` and `sqlite_stat4` and works out what such a
  table says its columns are made of, before anything else applies. So every function of SQLite but
  `count`, `length`, `substr` and `typeof` is replaced by one that does nothing, and the schema is
  loaded under a small limit of values and of program size. `LIKE` is such a function: the reader's
  own statements cannot use it either.
- Up to 50 MB is read unasked. A file of this computer's server, a file of a message, and one
  whose "Load anyway" was pressed are read up to 256 MB (`Source::Sized`; other files stop at
  64 MB). Upstream has no limit there: here the copy lies in memory, under the 512 MB that all
  open databases share.
- A database, an archive, a book and a font have a viewer of their own (`file_tools::viewer`), the same for
  a file of the thread's folder and one of a message, whose key is `("", id)`: `file_tools/bytes.rs`
  gets the bytes and says what is asked for again. One of a message stays as long as its tab.

## A book

- An `.epub` (`client/src/file_tools/epub.rs`, `app/file_tools/book.rs`, `file_tools_view/book.rs`)
  is drawn a chapter at a time by the page worker, as an HTML file is where there is no web engine
  (native-html.md): that process has no network, no files and no session, is killed when it takes too
  long, and draws the same on a Mac and on Linux.
- What a chapter names is asked for by the worker (`Said::Wants`) and read out of the zip, never got
  from the server. An address is put together under a host that does not exist, so `..` ends at the
  book's top. A file is unpacked to no more than the zip says it has, and a chapter gets 32 MB.
- A small book can hold lists that take minutes or all memory: it is always read beside the window's
  thread, and a list with an `<!ENTITY` or with elements more than 128 deep is not read (`roxmltree`
  has no limit on a long text that is named over and over).
- A panel that shows the book again begins at the top, so leaving it notes where it is to go back to
  (`book_left`). A mark with nothing in it has no place in Blitz: `place_of` takes what follows it.
- A chapter never runs scripts (`Chapter` in `page/src/host.rs`). Its links all get a `target`: Blitz
  would else follow one within the page by a scroll of its own, which nobody hears of.
- Dark: only a book that chooses no colour anywhere gets the app's; any other stands on white.
- The place is the part of the chapter above the panel, kept by file while the app runs, so another
  width or text size finds it again. `Input::Find` asks the page where the target of a link is.
- A page is at most 2^20 of the screen's pixels tall; what is longer in one chapter is cut.
- A guest's book is not drawn until its owner has let the message through: a page can hide its text.
- Left out: a book's own narration (SMIL), sound and video, "Read aloud" of a chapter (a person has
  agreed to have answers sent to a voice service, not books), columns and vertical writing.

## Excel workbooks

- A `.xlsx` file, of the project or of a message, is read and drawn by `crates/office`
  (`talia-native-office`) on betteroffice, the engine of the web app, here as Rust crates of exactly
  0.8.0. It is a crate of its own so that CI's kept build has it: only its own changes, or a change of
  the lock file, compile the engine again.
- The app has the file read in a process of its own (`talia-native --sheet-worker`, `src/sheets/`),
  over the same host as the PDF's (`pdf/host.rs`, `Worker<T: Talk>`): one for each open workbook, one
  question at a time, killed when it takes too long, when the tab is closed and when no pane shows it.
  On Linux it has 3 GiB of address space at most; macOS has no such limit. It gets the variables that
  find the fonts of the computer and nothing else of the environment. It is no sandbox.
- `check.rs` looks at the file before the engine does, with upstream's limits: 2,048 parts, 128 MB
  unpacked, 200 times its size, 250,000 rows, 2 million cells, 8 million places, 100 sheets, no XML
  declarations of entities. The engine's own limits are higher.
- A sheet is drawn as pictures of 1,024 by 512 points, two pixels to a point; only those near the view
  are kept. The engine draws a view from its first cell on, so a picture begins 1,024 points earlier
  and is cut: else words that run over from an earlier cell would be missing. Frozen rows and columns
  are the same pictures again, in parts that stick; an axis on which they would fill more than 70% of
  the view is not frozen.
- The engine cuts words where its frozen cells end, a merged title too. It is told after reading that
  nothing is frozen (`Op::SetFreezePane`), up to 200,000 cells: it copies them all for that. Above it the
  title is cut.
- Fonts: a font of the computer under its own name, or one as wide; else the engine's Carlito, which is
  as wide as Calibri. No others are brought along.
- Up to 50 MB is read unasked, up to 100 MB after "Load anyway"; a file of this computer or of a
  message up to 100 MB at once.
- In a workbook of a guest whose message waits the cells are pictures, so characters that cannot be
  seen are not named: a line over the sheet says it.
- Left out: the width of columns by hand, links in cells, a password, the values of cells for screen
  readers. `.xls`, `.xlsm` and `.ods` are not opened, as upstream.
- What it added to the download, everything else since the version before included: 4.65 MB on Linux,
  5.57 MB on a Mac.

## PowerPoint presentations

- A `.pptx` file, of the project or of a message, is the second kind of document in the view for a PDF
  (`app/pdf.rs`, `pdf_view.rs`): its slides are pages, so zoom, fit, search, marking, copying and the
  kept place are the same code. `Kind` holds what a person reads about each kind.
- It is read by `crates/office` (`slides.rs`) in a process of its own, `talia-native --slide-worker`
  (`src/slides.rs`). It speaks the PDF worker's words (`pdf/wire.rs`), and is started, limited and ended
  as a workbook's.
- `check.rs` looks at the file first, with the limits of a workbook's archive and upstream's 1 to 500
  slides. Up to 50 MB is read unasked, up to 100 MB after "Load anyway".
- The slides are below each other, each with its notes and "Hidden slide" under it, as upstream. The
  height of those words is measured (`slide_below`) and is a part of where the pages are.
- The place is kept as a slide and how far into it (`Held`): another width breaks the notes elsewhere,
  and every slide after them moves. Only a scroll by hand changes it. Near the end a slide does not come
  to the top; the one that was gone to is the current one all the same, else "next" would stay there.
- Page Up and Page Down go from slide to slide when a whole one is seen, Left and Right when there is
  nothing to scroll to at the side.
- Fonts: one of the computer under its own name, or one as wide; else the engine's Liberation Sans, which
  it sets as wide as the font that is named. Without any font a slide fails, so it is always there.
- In a presentation of a guest whose message waits the notes and the copied words name characters that
  cannot be seen; the slides are pictures, and a line over them says that they do not.
- Left out: movements, sound and video, links, a password. `.ppt`, `.pptm`, `.ppsx` and `.odp` are not
  opened, as upstream.

## Word documents

- A `.docx` file, of the project or of a message, is the third kind of document in the view for a PDF
  (`Kind::Document` in `app/pdf.rs`), with everything that view does. It keeps its place as slides do.
- It is read by `crates/office` (`document.rs`) in a process of its own, `talia-native
  --document-worker` (`src/documents.rs`), limited and ended as the one for slides.
- The engine lays out the whole document at once, but holds what is on a page for 100 pages only
  (`KEPT`), around the one that is asked for. Going further lays it out again. The engine's
  `with_render_layout` is not promised to stay (`doc(hidden)`): look at it when the version changes.
- `check.rs` has upstream's limits (`WORD_LIMITS`) for the text and what stands beside it. A document
  that is too long is cut before the engine gets it, after the last whole paragraph or table, and a line
  over the pages says so. A part that is not UTF-8, or says so, is written anew in UTF-8 before it is
  looked at: the engine reads a part as its first line says. Of more than 1,000 pages the first are shown; upstream shows none.
- The words of a page are its header, text, notes and footer. A paragraph that goes on in the next line
  is one line when it is copied, a gap without a space is a tab, and each cell is a line of its own.
- All pages are as wide as each other in the view, also one that lies across, as those of a PDF.
- Fonts: as for slides. No Asian fonts are brought.
- In a document of a guest whose message waits a line says that characters that cannot be seen are not
  marked.
- Left out: links, a password. `.doc`, `.docm`, `.dotx` and `.odt` are not opened, as upstream.

## The archive

Settings, "Archive": `app/src/app/archive.rs`, `archive_view.rs`,
`client/src/archive.rs`, `tests/it/archive.rs`, scenes `archive*`.

- `orchestration.getArchivedShellSnapshot` when the page opens, again when the
  list's stream says that a thread left it or sends the list whole
  (`ShellView::removals`), and when a connection comes back. A thread that is
  back in the list is not shown, without asking again.
- "No archived threads" only of an answer: while it is asked and after a failed
  asking the page says that instead, as the web app does.
- Search, unarchive, delete, and a right-click menu with the last two. A row
  does not open its thread, as in the web app. A link does (`open_linked`,
  `open_forked`): what is not in the list is asked of the server with
  `orchestration.getThreadLinkMetadata`, and only what it does not know is gone.
- A successful unarchive says nothing and has no undo, as in the web app. A
  refusal is a message, and a lost answer is said as unknown.
- Deleting is the sidebar's question and checks (`threads/delete.rs`); there is
  no second deletion. The row is read again at the confirmation. The worktree is
  asked about only if `orchestration.getWorktreeThreadIds` names the thread and,
  besides it, only what goes with it. It names archived threads;
  `getThreadFamily` does not, so the side chats and subagents archived with an
  archived thread are taken from the archive's own lineage, as the web app does.
- Missing: the web app draws the rows in chunks. Every row is drawn here; rows
  drawn as they scroll into view would need the settings page's scroll to be the
  list's.

## Starting a thread in other ways

Row 60 of the audit, begun. `client/src/starts.rs` (rules, checked against the web
app's `BranchToolbar.logic.ts` by `tests/upstream/starts.mjs`),
`app/src/app/starts.rs`, `starts_view.rs`, `starts_scenes.rs`, `new_thread.rs`,
`tests/it/starts.rs` (one walk through all of it on the real server).

- Over the field stands refurnish's heading, "What should we build in <project>?"
  (`draft_heading_view.rs`, `DraftHeroHeadline.tsx`). The project's name opens one
  list of every machine's projects with a search, pins and "Add project". What is
  only on another machine takes the new thread there with its words
  (`App::choose_project_on`). Whether the sentence fits on one line is estimated
  from its letters. With one machine every project has its own row, as in the app's
  other lists of projects.
- Without a project ("or start without a project" under the heading):
  `projects.ensureScratch`; the draft moves once the list has that project, and
  not if another thread or project was chosen since. The line is not there when no
  machine has a `scratchWorkspaceRoot`. It starts on this computer; where that has
  no folder for it, on the machine shown; else on the only one that has
  (`app/scratch.rs`, `useScratchProject.ts`). Until another machine has made its
  folder the button says "Preparing machine…" and the thread is not sent; the last
  choice counts, and a machine that is lost meanwhile gets nothing. "Run on" then offers every machine
  with such a folder. "No project" of the New tab page stays on that page's machine.
- The lists under the field ("Work in", "Branch", "Run on") float at their button and
  push nothing (`starts_view::float`), and so they do at the rows of the details
  card, which stands beside a new thread too: machine (where there are several),
  checkout, branch, changes, actions and limits (`panel.rs`).
  "Work in" is there before the server has said what the folder is, which counts as a
  repository until then (`knownIsGitRepo ?? true`); it goes, with its open list, where
  the folder is none.
- The machine stands in the strip as soon as a second one is known: a button where
  the project is on several, else only its name, also without a project
  (`spread_view::chip`). The web app leaves the name out for the machine it is
  served from; here nothing else on the page says where the first message starts an
  agent.
- A project's folder, on this page and on a new tab, is cut in the middle by the web
  app's rule (`client/src/middle.rs`, checked against `ui/middle-truncate.tsx` by
  `tests/upstream/middle.mjs`), so that its name stays.
- "Previous worktree" under "Work in"; the branch list with search, pages, switch
  and create; the base branch of a new worktree with "Start from remote".
- The list of a started thread has the same refs: a remote one is checked out under
  git's name with its upstream, and one of another worktree takes the thread there
  (its agent's session is detached; not while a turn runs).
  `tests/it/branch_remote.rs`.
- What the session may do, for both lists (the web app's rules): the started
  thread's list takes nothing without `orchestration:operate`, and nothing before
  the server has said what the session has, so no checkout is made that the thread
  could not record. Without `source-control:write` there is no new ref and no
  checkout from a pull request, and only refs that a worktree has are taken.
- From a pull request, in the list of refs: a typed number, address or checkout
  command, and the project's open requests. The dialog resolves it
  (`git.resolvePullRequest`) and checks it out in the folder or a worktree
  (`git.preparePullRequestThread`); the first send links the thread to it.
  `client/src/starts/pull.rs` (checked against the web app's code by
  `tests/upstream/pull_start.mjs`), `app/src/app/starts/pull.rs`,
  `starts_view/pull.rs`. Unlike the web app, the dialog's buttons are not switched
  off for a session without the right to write: the server's refusal is shown. A
  worktree made this way runs the project's setup script, and the
  server only logs a script that did not start.
- "Add project" at the end of the list of projects, and in the dialog that adds one: a new
  project from a name (`projects.createNew`, with a private repository on a code
  host if switched on), and a repository of a code host looked up
  (`sourceControl.lookupRepository`) and then cloned through the dialog's
  destination step (`projectClone.start`, as the web app does). The two forms hold
  no word of where they were opened from (`Main::open_new_project`,
  `Main::open_lookup`). `client/src/starts/projects.rs` (checked against the web
  app's code by `tests/upstream/new_project.mjs`), `app/src/app/starts/create.rs`,
  `starts_view/create.rs`. Not as the web app has it: its ghq folder layout for a
  looked-up repository is not read, the Git URL step does not take a pasted page
  address or `owner/repo`, and after a publish nothing suggests giving the host's
  app access.
- Once a second machine is known, every step of "Add project" and its two forms say
  which machine they work on ("On Desk"), and say so when it is not connected
  (`add_project::machine`). It starts with the choice of that machine, from those
  that are connected and may add one (for a new project, also have a folder for
  them); if only one can, it is taken without asking, and named. The dialog and the
  forms then are the chosen server's own, while the window goes on showing its
  server, so no step can ask or tell another machine; the window goes to the
  machine when the project is there. A machine that left in between is said to be
  away, and none takes its place (`app/src/app/adding.rs`). Not as the web app has
  it: a row has no environment id and no pin button (the shown machine is marked
  "Shown now", pinned ones come first), "New project" of the palette asks for the
  machine first instead of in its form, and with no machine left a sentence says so
  instead of an offer to connect one. A session whose rights are not known yet
  counts as one that may; the server then refuses. A part that has only one
  server's screen opens it with `Main::ask_add_project`, and the app asks for the
  machine at its next step.
- A project of several (one with tracked folders): a new worktree is offered even
  where the project folder is no repository, and a control beside "Work in" says
  which repositories it takes (`workspace.listFolders`, read again when the list
  opens): the checklist, a filter above 8, "Select all" and "Select none", and for
  a plain folder the branch to start from. The choice and that branch are kept per
  project on this device. `client/src/starts/repositories.rs` (checked against the
  web app's code by `tests/upstream/repositories.mjs`),
  `app/src/app/starts/repositories.rs`, `starts_view/repositories.rs`. The
  control's tooltip says where they start.
- `chat.newWithoutProject` opens a new thread without a project, or says why the
  server has none. A name that is being typed over a thread is kept first
  (`App::keep_typed_names`). `composer.workspace` opens "Work in" of a new thread; of
  a started one nothing, as in refurnish.
- A publish of a new project's repository that failed offers "Try again" on its
  notice. A folder with no `origin` is published from the git control (below,
  `app/src/app/publish.rs`).
- Before a send that makes a new worktree, the project's worktree commands that
  are not approved are shown and asked about, as `worktreeLayoutApproval.ts`
  does: `workspace.layoutCommands`, then "Approve and continue" sends exactly the
  commands shown to `workspace.approveLayoutCommands`, and only then the message
  goes. "Cancel" and Escape send nothing and keep the words. A session without
  `terminal:operate` is told it cannot approve, and nothing starts; words or
  thread changed while the question was open stop the send too. A list that
  cannot be read does not hold the send back (the web does the same): the server
  refuses unapproved commands itself. `client/src/starts/approval.rs`,
  `app/src/app/starts/approval.rs`, `starts_view/approval.rs`. Beyond the web:
  control and direction characters and look-alike blanks in a command are shown
  as `<U+XXXX>`. The project's settings page (row 73) shows the commands
  as Approved or Needs approval, approves and revokes them, and sends with the
  same `client/src/starts/approval.rs`.
- Also left from the review: no cancel while the commands are read; a start that
  became ready while another server was shown goes when that one is shown again.
- The settings page "Projects" (row 73, `project_setup` in client, app and view):
  the list, and a project's page with its name, icon (`project_setup_view::icon::of`
  draws it in every list), what new threads start with, its folders, the approval
  of its worktree commands and its removal. The page pins and archives a project
  (`project.update` through `places::projects::organize`; no question, as the web
  app asks none), where the server says `projectOrganization`. An archived
  project is left out of every list that picks a project, pinned ones come first
  (`App::pickable_projects`), and adding its folder again brings it back. The
  page's Actions part (`project_setup_view/actions.rs`) adds, edits and deletes
  the project's actions and imports the scripts of its `t3.json`, with the code of
  the thread's card (`actions.rs`, `Owner`: the open thread's project, or the
  page's); the form has no keybinding field, as the card's has none. It says when
  `t3.json` does not parse or its scripts do not decode (the web app checks the
  whole file). The list of pictures for an icon draws its rows as they come into
  view and asks for the thumbnails of those alone. The sidebar's gear and the palette's
  "Project settings" open it; the old dialog is only the question before a
  removal. The question and the Danger row say when the server's settings delete
  worktrees with their threads (the web app does not). A press on Approve or
  Revoke counts only 500 ms after the commands came, and after an answer that did
  not arrive they are read again. Every page that changes a project's entry of
  `projectSettingsOverrides` holds it with `hold_project_entry`, since the server
  replaces it whole. The Lucide drawings are generated
  (`client/tests/upstream/project_icons.mjs`).
- The list has the projects of every paired server, those that are away too, a row per
  group as in the web app (`App::listed_projects`), with the machines only where two
  groups have one name. A press opens the shown server's copy, or one that is connected
  while that is not, on its own server (`App::open_project_page_on`). Unlike the web
  app, a page is of one checkout and writes its defaults, folders and removal there: the
  others, and a second project at the same folder, are opened from its "Checkouts".
- "Checkouts" (`project_setup_view/checkouts.rs`) gives every checkout of the
  project's group its grouping rule, kept on the device as the web app's
  `sidebarProjectGroupingMode` and `…Overrides` (`shell::groups::Rules`, checked
  against upstream in `tests/upstream/groups.mjs`). The device's own rule is the
  switch "Project grouping" (General, Sidebar): off is "separate", on is the mode
  it was last on (`lastEnabledProjectGroupingMode`, the web app's local key).
- The worktree commands are read when the page opens, after an approval and on a
  new connection; a read that failed has Retry.
- For tests: the folder of `Home::new()` is not a git repository until the test
  runs `git init`. A draft that holds an earlier worktree writes it into its row
  (`Draft::hold`), where the message field's lists read the folder.
- What surprised: Rune's `El::autofocus` moves the focus only in a modal, so a
  list that opens from a button has to ask with `tx.focus`.

## Git, editors and pull requests

`client/src/commits.rs` (what is offered, the run of `git.runStackedAction`, its
progress, recorded from the web's own code by `tests/upstream/commits.mjs`),
`app/src/app/commits.rs` and `app/src/git_actions.rs` (the card's buttons, menu,
commit dialog, default-branch question, list of editors), `…/pulls.rs` and
`git_actions/pull.rs` (the card's pull request row and its page beside the thread:
reading and merging). The method that was chosen last is kept only while the
app runs.

- The web hides the card's git actions until they are switched on; the native
  app has no such switch and shows them.
- Not built: cancelling a push, keeping the preferred
  editor across starts, commenting and reviewing on a pull request, its diff,
  auto-merge and stack merges.
- Of several open links the web names the top of a stack; here the newest wins.
- The merge question names failing or running checks, not ones that await an
  approval or an action.
- No test commits, pushes and pulls through a real server and a bare repository.

An open file change in the work log is the web's: the files, the lines added and
removed, "Open diff", and of a failed one what it would have changed. No patch
in the row. The button shows the Diff tab's "Tool call" scope, read with
`orchestration.getTurnItem` of the thread the call is one of (a side chat, or
where a fork has it from) and built by `client/src/changes/tool.rs` (checked
against upstream's answers from `tests/upstream/tool-patch.mjs`, the names of
the row against `file-change.mjs`). The scope is not remembered for other
threads, and a rolled-back turn's call gives way to the branch's changes.

Comments on lines of the diff: `client/src/review.rs` (the excerpt, its label,
where the lines are after the patch is read again, and the context records,
checked against upstream's answers from `tests/upstream/review.mjs`),
`app/src/app/review.rs` and `app/src/diff_comments.rs`.

- "+" beside a line, then a comment or a quote of the lines. It is a chip in the
  message field, the same pill as a quoted answer's, and goes as a
  `review-comment` record beside the words. A sent message shows it as a card.
- The records are kept by thread (`Record`, which serde writes as the wire has
  it). A thread's draft file holds those its words link to, so they outlive a
  quit with the words.
- Nothing over the diff counts the added comments: refurnish has no `DiffReviewTray`. A comment is
  taken back with its bin or its chip.
- The box of a comment is dictated into (`Field::Note`): "Done" and "Quote" wait for the words, and
  Escape drops the recording first. Where the box leaves the screen (another tab, a folded file,
  changes read again without its line) the microphone closes and the words go into the comment,
  which waits there; "Done" pressed before that still adds it.
- Without a speech model on the server the box's microphone is "Set up voice input" and leads to the
  voice settings; the web app opens a dialog over the box. With voice off, or with nothing chosen and
  no server on this machine, there is none, as there (`offerSetup: false`).
- Ctrl+C copies marked text before the lines chosen by their numbers. Both come with the removed
  lines among them; side by side, marked text keeps to the side it began on.
- The new-thread screen has no diff, so a comment needs a thread that exists.
- A sent message's card names the file, the lines and the section and quotes the
  lines (`Record::quoted`); a pull request's summary is its chip alone. A press
  on a comment's chip in the field opens the same card. As the web app, it does
  not go to the line in the diff.

The Diff tab of a project with several repositories: `client/src/changes/repositories.rs`
(which are reached, and a turn's patches per repository, checked against upstream's
answers from `tests/upstream/diff-repositories.mjs`) and `app/src/app/changes/repositories.rs`.

- The Git scopes read the thread's folder or one reached repository, picked in the
  header; a folder that is none reads the first. Its status is followed, and its
  commits and branches are listed in its folder. The pick is kept only while the
  app runs.
- A turn that changed repositories shows all their patches, each file named from
  the thread's folder, or one repository's.
- What can be done with the diff is in buttons at the right of its bar, as in refurnish
  (`diff_panel::tools`); "Hide test files" is there only where there are some, and is the pull
  requests' setting.
- `diff_panel::head` measures what the names in the bar need and gives the room out: the lines
  gained and lost go first, then the switches and "Diff layout" into one menu, "Diff options",
  then "Refresh diff" and "Collapse all files" into the same one, and only then is a name cut, that
  of the base last. This is ours: the web app's Diff tab cuts the base
  to its arrow beside all of its buttons, and has such a menu only in the code tab of a pull request
  (`PullRequestCodeTab.tsx`).
- Not built: the web's lines and totals of a turn in the conversation and a file
  link's "Open diff" still count the thread's folder only.

### How their answers are read

- `client/src/lenient.rs`: the server may write `null` for a member it may also leave out, and a later server may add a
  row this app cannot read. `null` reads as left out, and such a row is left out alone. Strict on purpose: a pull
  request's `checks` and changed files, where a silent gap would mislead.
- `client/src/contract_tests.rs` makes each answer from the contract's schema: everything, the least, and at each place
  that allows it a `null` or an unknown word. A new answer of git, pull requests or issues gets one line there.
- 97 of the contract's error classes carry no `message` on the wire: upstream's classes make it of their fields.
  `client/src/refusals.rs` has those sentences, and `Refusal::text` is made of them where the answer comes in
  (`rpc.rs said`). Only what `refusals::read` names stays JSON there, because the app reads its fields: show it with
  `commits::refusal_words` or the words of its page. `tests/upstream/refusals.mjs` records what upstream says.

## The pull requests page and its page of one (rows 62, 63)

What was there before this area (`pull-review`): the list with search, filters and
saved views; in the page of one the checks, the comments to read and merging.
Of the rest, in the web app's order:

- quick actions on a row, the menu of forges: built here (below);
- approve or ask for changes, reply and resolve: built here (below);
- reactions: built here (below);
- labels: shown on rows, not changed; reviewers: not there;
- title and text: shown, not edited; close and reopen in the page: not there;
- update the branch and auto-merge: built here (below);
- code with "viewed", and the timeline: built (below);
- a thread from a pull request: not there.

`client/src/pull_review.rs` (what a row offers, what a forge is called, what
is said of a refusal; held against the web's code by
`tests/upstream/pull_review.mjs`), `app/src/app/pull_review.rs`,
`app/src/pull_review_view.rs`, scenes `pulls-quick*`, `pulls-forges*`.

- Shift shows a row's buttons, which act at once, as in the web app. "Merge"
  reads the pull request and its stack first and sends the head it read.
- Not built: the web's drag over "Close" to close several rows, and a forge that
  a project has but that no list has named yet is not in the menu.
- Comment, approve, request changes, reply, resolve and react:
  `client/src/pull_talk.rs`, `app/src/app/pull_talk.rs`,
  `app/src/pull_talk_view.rs`, scenes `pull-talk*`. A verdict and the page's
  merge button name the head that was first shown, until "Load new commits".
  The composer's words stay until the host has them, also over a quit
  (`pull-drafts.json`); an open reply does not. Return is a new line, with the
  command key it sends. Without `source-control:write` nothing that writes on a
  forge is offered. A lost answer, a 5xx, a 408 or a time-out is said as "it may
  have been done". Which modes are offered is
  inline in the web's components, so it is not held against its code.
- Saving a title or description reads the host first and sends only over the text
  the rewriting began with; else it shows the new text and waits for a second
  press. "Close with comment" takes a second press, not sooner than 0.7 s and
  within 3 s.
- A comment the host lets the viewer edit is rewritten in place, and saved as a
  description is.
- A title, description or comment being rewritten and not saved is lost at a quit, as in the
  web app.
- Not built: comments on lines of the code from this page.

Where it stands with its reviewers and the code under a remark: `client/src/pull_reviews.rs` (each
person's newest verdict, held against the web's code by `tests/upstream/pull_reviews.mjs`), the
folded reviews row under the checks (`app/src/pull_checks_view.rs`), and in the summary's conversation the thread's lines with "Unresolved". Scene
`pull-standing`. Not built: the web app's "Fix in a thread" on a remark.

Update branch and auto-merge (`pull-branch`): `client/src/pull_branch.rs` (held
against the web's code by `tests/upstream/pull_branch.mjs`),
`app/src/app/pull_branch.rs` and `pull_branch_view.rs`, in the page's merge card.

- Behind its base and mergeable: "N commits behind …" with "Update branch" and
  "Update with rebase", as far as the forge and the person allow.
- "Auto-merge" (first where the checks are not through) takes a second press.
  GitHub merges at once on it where nothing required holds the pull request, so
  it goes the way a merge does: read again, sent only if head, base, checks and
  method still are what was asked about, and the next read says merged, queued,
  or on. The question says so and counts the checks.
- "Update with rebase" takes a second press too, under upstream's sentence.
- "Disable auto-merge" and "Remove from queue" take one, in a stack as well;
  who may not is told why. While it is armed, "Merge now" stays.
- A lost answer or a 5xx is said as "it may have been done", and the page is read
  again.
- A layer of a stack offers on its own only switching auto-merge off, by the
  stack's number, and nothing while queued; the rest is done to the whole stack.

The whole stack (`pull-stack`): `client/src/pull_stack.rs` (held against the
web's code by `tests/upstream/pull_stack.mjs`), `app/src/app/pull_stack.rs` and
`pull_stack_view.rs`, a card on the page of any of its layers; scenes
`pull-stack*`.

- The layers, the top one first, and "Merge stack": asks, naming every layer it
  lands with the commit sent for it, the base, the method and what stays open
  above. "Merge" does not answer within a double click; Return says no. Where the
  question came by itself (the stack changed), nothing of it answers that long.
- After the yes the pull request and the stack are read once more. Where either
  differs from what was asked about, nothing is sent; where only the stack
  changed, the question comes again. Upstream sends at once and leaves this to
  the server, which checks the heads but not the base.
- One request, never sent again by itself. Then each layer is said to be merged,
  not merged or unknown, from the stack as read afterwards; what was not read is
  unknown, also after a refusal.
- While a request is on its way, or after an answer that leaves it open, nothing
  is written to any pull request of that stack, on whichever page or project,
  until the result is dismissed or a read shows it all done. It is kept by the
  stack's address in `pull-stacks.json`, over a new pairing and a quit. Upstream
  dims only the menu that sent it.
- The question names the failing or running checks of this page's pull request,
  says that the other layers' checks were not read, and marks a layer whose head
  moved since it was last seen. An arming says that later commits are merged too.
- A layer that is closed, a draft or without a commit, and commits on this page
  that were not seen, dim the button and say why.
- "Rebase stack" goes the same way: the question says the branches are rebased
  from the bottom up and that a failing layer leaves the earlier ones rebased;
  each layer is then said to have a new head, not to, or to be unknown.

The rest of the web's menu is a row on the page (`pull-branch`): copy link,
number and checkout command (`tests/upstream/pull_checkout.mjs`; a Bitbucket
clone's folder is `talia-pr-N`), draft, close, reopen, revert, delete branch,
approve workflows. Close, revert, delete and approve take a second press under
what they will do; a delete says when the pull request was not merged and names
the open layer of a stack that stands on the branch. An approval names the head
that was seen, which the server refuses once it moved, and is not offered past a
newer head. A revert is sent once per head unless the host refused it.
`tests/it/pull_real.rs` closes and reopens on a real server.

From a pull request into a thread (`pull-ask`): `client/src/pull_ask.rs`,
`app/src/app/pull_ask.rs` and `pull_ask_view.rs`.

- "Ask a question" and "Explain this PR" write into the thread beside the page,
  else into a new thread of the project; nothing is sent.
- "Check out" is a button of the page's header with a list: in a separate worktree
  or in this repository, and on which machine.
- "Add to chat" under a remark of the conversation, a review of the Timeline and
  a conversation of the Code tab, while a thread is beside: the pull request's
  chip once, then the remark's. A forge's words are used ("MR").
- A GitHub review's chip takes its link and the line comments it posted, and
  says when more may exist, and a long review is cut between letters, not
  graphemes. A remark goes without its HTML comments: which those are is what the
  Markdown reader says is raw HTML, as on the web, so one in code, after `\`, or
  left open inside a line is seen. A record's words are cut to 16,000 UTF-16
  units.
- A host's raw HTML in descriptions, remarks, reviews, the guide's words and
  issue bodies is written as Markdown before it is drawn (`client/pull_html.rs`),
  and a chip is made of the same: scripts, styles, comments and tags go from
  both, and a fold is drawn open. Of that Markdown a chip sends only what is
  drawn: what no drawn part covers is dropped (link definitions, uncited
  footnotes, extra cells, words after a fence's language, a link's title, a
  picture's words), and the invisible, bidi and tag letters.
- A `<table>` becomes a table of Markdown (`client/pull_html/table.rs`), with
  empty cells where one spans others. It stays its rows' words, one row a line,
  where a table cannot stand (in a list, a quote or an open link), where a cell
  holds code, lists or tables, and past 128 columns. `<b>` in a cell is not bold.
  One without head cells has its first row in the head, drawn like the others;
  a text with such a table loses the fill of its other tables' heads.
- "Add to agent" beside "Add to review" in the Code tab: what was written and
  the chosen lines into the thread beside, else a new one. Not built: the same
  where the person may not comment on lines, which has no "+" here.

The Code and Timeline tabs (`pull-code`): `client/src/pull_code*`,
`client/src/pull_timeline.rs` (order of files, test files, folds, rows of the
timeline and body previews are held against the web's code by
`tests/upstream/pull_code.mjs` and `pull_timeline.mjs`), `app/src/app/pull_*`,
`app/src/pull_*_view.rs`, scenes `pull-code*`, `pull-timeline*`.

- A "viewed" mark is written to the host under the person's name, one write at
  a time, with the version of the file that was on the screen.
- As in the web app, files start folded while "Default diff file state" is
  collapsed, which it is by default.
- When a timeline was last looked at is kept in `pull-timeline-seen.json`.
- Not built in Code: previews of changed images, "Add to agent"; the tree and
  "hide tests" are not kept across starts.
- A link into the diff of the page that is shown, pressed in its words, opens
  the Code tab at the file and line (`client/src/pull_code/link.rs`, held
  against `shared/pullRequestAnchor.ts` by `tests/upstream/pull_link.mjs`;
  `app/src/app/pull_code/link.rs`). GitHub's old MD5 names are not matched.
- Comments on lines (`client/src/pull_code/comments.rs`, held against
  `resolveDiffReviewAnchor` by `tests/upstream/pull_lines.mjs`;
  `app/src/app/pull_lines.rs`, `pull_lines_view.rs`, scenes `pull-lines*`) are
  only held for a review, as in the web app, in `pull-drafts.json` beside its
  summary. The composer sends them with the review and takes them out when the
  host has taken it; after a lost answer they stay. Conversations stand under
  their lines, those without a line above the diff. A comment not yet added to
  the review is lost at a quit.
- Unlike the web app, a comment keeps the head of the diff it was written on.
  It stands under a line only of that diff, and a review of another head (or of
  a file without the field) needs "Send them as they are". The diff's head is
  that of the page's read before it: a push between the two reads is not seen.
  GitLab and Bitbucket post a review's parts one by one: what was sent there
  is doubted (on disk, from the send on) until the host takes it. A doubted
  comment goes again only after "Send them as they are"; one found in a new
  conversation of one's own is taken out, and that is said. The diff is read
  only after `pullRequests.invalidate`: the server keeps it for minutes.
- Unchanged lines open from `pullRequests.diffFileContents`, taken only where
  the two texts are those of the patch (`client/src/pull_code/context.rs`, held
  against the web app's `reproducesPatch`). A line outside the hunks takes no
  comment, and a conversation on one stays above the diff.
- Pictures of the page (`client/src/pull_media.rs`, held against the web app's
  media addresses by `tests/upstream/pull_media.mjs`; `app/src/app/pull_media.rs`,
  `pull_media_view.rs`, scenes `pull-media*`): a changed picture of the diff as
  it stands in the shown commit (GitHub only, and no "before", as in the web
  app), and the pictures a text names, fetched by the server where the host asks
  for a sign-in. Videos stay links. A picture that is not alone in its
  paragraph (in a table, a link, a heading, beside another) stands in its line,
  as in a chat (`media/lined.rs`), as wide as its tag says or it is, and no wider
  than the text; in a table the columns with pictures share what the words of the
  others leave. The width of a text is known only once it was laid out, so its
  first frame counts with 480 points. A link that holds one picture and nothing
  else has no sign beside it, also in a chat; pressed, it opens the picture if it
  leads to it, else its address. The bodies of issues still show no pictures.
  The web app has no upload into a comment, and no edit of a held one.
  The addresses are a stranger's, so (`client/src/pull_shelf.rs`): a text's
  pictures are got when it is on the screen (a whole text at once, where the web
  app loads each picture), six at a time, at most 300 a page; 192 MiB of pixels
  and files are kept, the oldest not on screen go first, and all of a pull
  request's when its page is left. Each is scaled to 1600 points and refused
  over 32 MB or 32 million pixels. A failed one stays failed until pressed.
  HEIC and TIFF cannot be drawn here and are links, on Linux AVIF too.
- Left out of this version: completion of names in a comment's field.
- Left out of this version: dictation in it.
- Not built in Timeline: avatars, where it was scrolled to.

## Project actions

Every row says the command a press would start, all of it, also for what
`t3.json` offers: that file comes with the repository. The form saves only when
the server has answered, and nothing else is saved while one is on its way (the
web app queues). Deleting asks first, and no button of the question answers
until a double click would be over.

A press is bound to what its row showed: the key and the handler have the id and
the command (an offer: name and command), so a list that changes under the
pointer starts and imports nothing. The form and the delete question hold the
action as it was; once it is changed or removed elsewhere they change nothing.
Nothing is saved before the server's settings have arrived, and the entries the
client cannot read stay in the list that is written. Characters that are not
drawn, or that turn the order of others round, are shown as their numbers. The
command field takes lines; Cmd or Ctrl with Return saves.

An action has an icon and, if wanted, a preview address that is opened once a run
has typed its command, without waiting for the server to answer, as in the web
app: as a tab of the Browser where the server draws one, else in this machine's
browser (a loopback address becomes the server's host when that is on a private
network). The web app opens nothing in that second case. The card shows a dot and
Stop while a server of this thread listens on the address's port. The action run
last is a device preference.

Missing against the web app: an action's keyboard shortcut (deleting an action
leaves a shortcut the web app gave it) and the Servers section of the card.

## Choices of this device on several servers

The disk is the one copy of the device's choices: a write reads, changes and writes under
`choices.lock`, and every server's screen reads again after a write (`client/src/device.rs`,
`app/src/app/device.rs`). The details card put away is still per screen and in memory only.

## What is not sent

`client/src/unsent.rs` is all of the reading, writing and deleting;
`app/src/app/unsent.rs` says what of the window goes there and writes it on a
thread of its own, after a pause of 300 ms in the typing (at once when a message
goes or is taken) and at a quit. In the app's folder, `servers/<server>/drafts/`
has a JSON file for each thread and the bytes of pictures beside them, mode 0600.
A server that is removed: `Store::forget_unsent`, after what kept its drafts has
ended.

- A quit writes everything. A crash or a kill keeps all but the words of the
  last pause. A full disk keeps each file as it was, still removes what was
  sent, says so and tries again at the next change and at the quit; what never
  reached the disk is gone when the app goes.
- Nothing that was pressed goes out later by itself. After a restart a message
  that was not answered is in its field again, and so is a new thread's, unless
  the server lists the thread. If the server took a message and the app was
  killed before it heard so, the message is both sent and in the field, and the
  window says that this is not known. A doubt that was said before the quit is
  not kept.
- A draft file that cannot be read, or one whose picture or file is missing or
  damaged, is set aside as `.bad` beside the others, and the window says so.
- There is no lock. Two apps on one folder: the last to write a thread's file
  wins, what one has sent can still be a draft of the other, and a picture can
  go from disk when one removes bytes the other still names.
- As in the web app nothing grows old. Past 100 MB of pictures and files for one
  server, the rest is not written and the app says so.

## Other ways to send

`app/src/app/ways.rs`, `ways_view.rs`, `client/src/ways.rs`, scenes `ways-*`.

- Send while a file goes up: the message waits and goes when the last file is
  there. This is the one press that goes out later by itself, as in the web app:
  Esc, "Cancel", a change to the words or files, a lost connection or a failed
  upload takes it back, and it is not kept over a restart. A new thread's is
  not started once its page was left; a toast says so.
- The server throws away an upload no message named within a day. A file taken
  more than 23 hours ago is sent up again before its message goes, and a
  refusal that names a file as missing offers "try again" on it. The web app
  asks for the file's address first and uploads only what is gone; here the age
  decides, by this computer's clock.
- With the field focused, the web app's keys: Mod+Return (no turn running) sends
  and opens the next thread, Mod+Alt+Return sends and opens a new one, and on a
  new thread both start it in background.
- Mod+S puts the words, pictures and files aside; with an empty field it takes up
  the only one, or opens the list. Any thread can take one. Kept with the drafts,
  and so per server: the web app has one stash, and removing a server here
  removes its stash.
- The provider's suggested next prompt stands as the field's placeholder
  (`promptSuggestionsEnabled`); Tab, → or the "⇥ Tab" button writes it, Esc puts
  that run's away.
  It is not offered while a dictation for that field runs, as in the web app.
- While a dictation for what the field holds runs, the round button is Send, never Stop or "Resume
  thread": a press stops the recording and sends once the words are there. Words for something else than
  the field holds now (a question came meanwhile) are shown in the box over it.

## What is written in the message field

`client/src/writing.rs` has what the web app's editor does, done to plain text, and
is compared with its code (`tests/upstream/writing.mjs`). The app's side is
`app/src/app/writing.rs` and `app/src/writing_view.rs`.

- A pasted text of 32 KiB or more, or one that would take the message past 120000
  characters, is attached as `pasted-text.txt`. Ctrl or ⌘ with Shift and V keeps
  it in the words. Lines pasted into a list or a quote go on with it, and code
  takes them as they are.
- Different: the web app keeps a numbered list pasted into a bullet list (and the
  other way round) as a list nested in it; here the text is what was pasted. A
  queued message that is edited takes no file, so a long paste stays text there.
- Files copied in a file manager and pasted are attached in their order, as dropped
  ones are, and go before the names or the picture that stand beside them on the
  clipboard (`writing_view::files_of`, also in a side chat). The web app does so only
  where the text is the files' names. While a queued message is edited the names are
  pasted: it takes no attachments. A window reads the files of a paste, a drop and
  the dialog beside itself, on the thread that makes pictures ready
  (`settings_chat.rs`); a message sent meanwhile waits for them. HEIC and HEIF are
  refused by name, where the web app converts them. `scripts/mac-run` copies files in
  Finder and pastes them into the app.
- A paste keeps the addresses of the links in the clipboard's HTML,
  `[words](url)`, when the HTML and the plain text say the same words
  (`client/src/pasted_links.rs`, compared with the web app's code by
  `tests/upstream/pasted_links.mjs`). Only `http`, `https` and `mailto`; not in
  code, not as the answer to a question, not with Ctrl or ⌘ with Shift and V. A
  picture goes with the words, or instead of them, as the HTML says. Different:
  our own HTML reader knows the common character references only, and a page it
  cannot read to the end keeps its plain text; which `$` of a link's words gets a
  backslash follows the table copy's simpler rule. Nobody has pasted from a
  real browser.
- Return (with Shift where Return sends) goes on with a list, a checkbox or a
  quote, and an empty item leaves it. In a fenced code block Return is a line of
  code, ⌘ or Ctrl with Return sends, and two empty lines at the end leave it.
- With the caret in a code block its language stands over the field, with the
  web app's list to search (`parts::searched`), which floats by its button and
  hangs on that of its own pane. Different: the keyboard goes back to the message
  after a choice and after Escape.
- What is sent is the Markdown the web app's editor gives for the same words:
  the empty lines around lists and quotes, and the fences of code, are its own.
- Different: the field draws no bold, lists or code boxes, so the fences are
  seen. Tab does not indent an item. Return on a line that opens a block only
  starts a new line. No bigger field: the web's desktop app has no such control.

Words in a line over the message field stand in a column, not a row: a row keeps them on one line and they run out of a narrow pane (217: the composer's notice, the warning over a link's words, "Asking <machine>…", the error of a question).
The line of the pill may be no wider than the field (`pill_view::foot`): a child of a row does not
shrink by itself in Rune, so without that its own `flex_wrap` never took effect and its buttons were
cut off. The width stands on a box around the line. Rune's engine (45b360c) measures a line that
wraps at its own `max_w`, or inside another one that wraps, one row high, and the pill, which is as
high as what is measured, then cuts off the rest; taffy 0.17 measures the same tree right. Upstream
hides what a notice says beside its title in a field under 400 px and gives it behind an "i"; here
it goes under the title.

## A pasted key

`client/src/pasted.rs` recognises a key as the web app does
(`tests/upstream/pasted.mjs`). `app/src/app/pasted.rs` holds the ones that wait,
`app/src/pasted_view.rs` shows them and "Add a secret" (the attach menu and
`/secret`).

- A recognised key is taken out at the paste (`Main::paste_text`), before it can
  be in the field, so no draft, undo step or file of the message holds it. It is
  in memory only, in `Key::value`, which nothing prints. What the server says of
  a refusal to save it is not shown.
- "Paste as plain text" and "Paste as is" put the key into the words, as in the
  web app. A dropped or dragged text is not looked at.
- A key belongs to the field it was pasted into (`Place`): a thread's message,
  or the field of its side chat or subagent, where it is offered in the same way.
  While one waits, neither a message nor an answer goes, and the prompt is not
  stashed. "Add a secret" and `/secret` are the thread's field only.
- While keys are being saved, the field they go into is not swapped by editing a
  queued message or going back a question. A question that arrives or is
  withdrawn meanwhile still swaps it, and the reference lands in what is shown.
- The reference goes in as an edit: the caret and undo stay. In a sent message it
  shows as a chip with the key's name (without the web app's key icon).
- Different: while the server's settings are not loaded, a pasted key is held
  aside; the web app pastes it.
- Missing: one pasted key does not fill an agent's open secret request, and the
  secret providers and their references are not offered.

## Places: the message field's menus, attachments and projects

`client/src/places/` (the rules, checked against upstream's answers from
`tests/upstream/places.mjs`), `app/src/app/places.rs`, `app/src/app/project.rs`,
`mentions.rs`, `attachments.rs`, `add_project.rs`, `project_menu.rs`,
`clone_banner.rs`.

- `@` files, folders, threads and machines, `#` pull requests, `/` commands,
  `$` skills; pictures with thumbnails and
  other files as attachments; a model of another provider in an existing thread.
- A project is added from a folder or by cloning a Git URL, renamed and removed.
  Removing deletes its threads and never its files; the question's button ignores
  a press for half a second, and the command names the threads that were counted,
  so the server refuses if there are others by then. A shell item the client
  cannot read holds that count's sequence back and has the list asked for anew.
- `projectClone.start` answers when the clone has only begun. The banner over the
  message field follows `subscribeProjectClones`; nothing is sent until the clone
  is done.
- Not built: HEIC and TIFF pictures, pictures over 10 MB, filtering the list by
  project.

### Context without copying (row 50)

Each becomes a link in the words and a record with the message; the record is
compared with the web app's functions (`tests/upstream/`: `mentions.mjs`,
`aside.mjs`, `pull-mentions.mjs`).

- Selected terminal output ("Add to chat", with the terminal), comments on lines
  of a file (with Shift and a line number the comment being written reaches to
  that line), a file or folder from the tree.
- Another thread: offered by `@`, "Add to message" on its row, or
  dragged from the list into the message (also a settled one). Where the server
  links other machines, `@` also offers the threads of those this app is
  connected to.
- A thread of another server dragged into the message goes as a chip where this
  server links that one, else as a file with its transcript (`thread_drop.rs`,
  `thread_file.rs`; `thread_file.mjs`). The message waits for the file.
- `@` offers threads first, then machines (paired ones and those this server links), the
  provider's models (`model_mentions.mjs`), projects and files; `#` offers the project's pull
  requests alone (`places/pulls.rs`).
- The list is the upper part of the field's card (`mentions.rs`): as wide, on its edge, whose
  corners are square meanwhile. One line a row, no headings and no line of keys, as in refurnish;
  the chosen row shows words that do not fit under its label.
- A thread in these lists says "Thread", "Thread on <machine>" or "Side chat" and no age, and
  commands and skills have no sign, as in refurnish. The chosen row is brought into sight
  whenever it or the rows change (`mentions.rs`), so an answer that comes late hides nothing.
- The four lists also open in the field of a side chat, a subagent or a thread beside a workflow,
  with what that thread's folder and provider have (`Mentions::beside`). `/fork`, `/clear`,
  `/secret` and `/usage-limits` act on the open thread and its field, so they are missing there.
- Differs from the web app: a model is written as words, with no chip; a model
  that is chosen but hidden is not offered; a transcript's items are written as
  the server sent them (the web app writes them again from its schema); a new
  thread whose words name threads stays on this server, with no choice among
  those that can read them all. `#` asks the server once at a time where the web
  app waits for typing to pause.

## An agent that waits for something else

An item with no screen here (a card for feedback, or a kind that is
newer than the app) is a line that says so (`Kind::Unshown`), and one that waits is never folded. The
rowless kinds are named in `thread.rs`; none of them asks the user anything. The list says "Input"
for a waiting secret or link because the server lists those as questions; it lists a hand-off no
more than the web app does. A card's `failure` is words where an error's is an object: reading it as
an object made the whole thread unreadable.

The four cards below keep their state in the `Pane` (forms, dialogs, lists), because it belongs to
the thread on the screen: it is made when the pane's rows are (`keep_cards`), and goes when the pane
leaves the thread. Another server clears it, and showing this one again makes it anew. A side chat
beside the thread has the same forms. A card in the pane without the keyboard answers for its own
thread; its dialog or list is drawn for the keyboard's pane only, so opening one takes the keyboard,
and it closes when the keyboard leaves (the link's dialog stays while a link is under way). Each call
that carries something typed is marked `Call::private()`, which keeps the payload out of `Debug`.

A refused answer is told in the web app's sentence for the server's reason (`secret::failure`,
`link_request::failure`); a reason the app does not know is "Could not answer the request."

### The secret card

`client/src/secret.rs`, `app/src/app/secrets.rs`, `app/src/secret_card.rs`. What is typed goes one
way: a secure `TextInput` → a `TextEdit` in `Secrets` (no history, nothing copied out, wiped when
dropped) → `Request::save` → `Call::change("secrets.answerRequest").private()` → the socket. It is in
no draft, notice or log; the call does not print its payload; of a refusal only the server's
reason is read, never its text. A form goes when its card is answered, and all of them when another
thread or server is shown. Missing: a value taken from a password manager's reference (the web
app's `SecretSourceSelect`; it offers it only when the server's config says
`secretRequestReferences`, which talia's server does not say yet), and pasting into the card from
the message field.

Rune gives a secure field no name in the element list, so a test finds it by its path; and it asks
for a field's `TextEdit` when nothing was typed, so typing does not clear the card's error.

### The card of an MCP sign-in

`client/src/mcp_sign_in.rs`, `app/src/app/mcp_sign_in.rs`, `app/src/mcp_sign_in_card.rs`. A notice
that asks (`mcpSignIn.requested`) is the card and its dialog, as in the web app. The page opens only
as http(s), its host stands over the button, and Rune keeps the link out of its logs. The address
pasted back holds a code: it is in a secure field (shown, as in the web app, but with no history)
and goes only into `provider.mcpSignIn.complete`, which is not printed. The dialog, and it with it,
goes when another thread or server is shown. A session without `providers:manage` gets a line.

Not built: the server's own icon, the toast "Signed in to …" (the card says it), and the buttons
on the notices that do not ask (they are plain lines).

### The card of a move to another machine

`client/src/handoff_request.rs`, `app/src/app/handoff_request.rs`, `app/src/handoff_card.rs`. This is
the card the agent raises; "Continue on another machine" of the thread's menu is `handoff`, whose
machines, projects and permission check the card reuses. The card asks
the server which linked machines can take the thread, names the one it is on, and sends nothing
until "Move" or "Not now". A machine that is not linked is said on the card, and opening the list
asks the server for the machines again. A lost answer says the server did not answer and leaves the
card as it was. A session without `orchestration:operate` gets the reason instead of the buttons.

"Link and move" (`client/src/handoff_link.rs`, `app/src/app/handoff_link.rs`,
`app/src/handoff_link_view.rs`; these three are the files to read, with `Ask::PeerCode` in
`client/src/access.rs`): the list also has the other connected servers this session may link, which
the server did not offer and has no link to. The code is made on that server's own connection at the
level the card shows, goes into one `peerLinks.link` naming the machine it must reach, and the
move is sent only after the link was confirmed. A lost answer ends it with the web app's sentence
and asks the lists again; nothing is sent twice. The window carries the code between the two
screens (`relay_handoff_links`), and the move goes on if the user looks at something else.

"Add project and move" (`app/second_machine.rs`) stands where the chosen machine has no such project
and can clone it. Not built, so hidden: the same for a machine that has to be linked first, synced
projects of a linked machine, and the machines' own icons. A connected server that offers no links itself is not listed to be linked
(the web app lists it).

### The card of a link to a machine

`client/src/link_request.rs`, `app/src/app/link.rs`, `app/src/link_card.rs`. It gives another
machine to the agents, so: the dialog shows the address the pairing code will go to (scheme and
host) and says this app cannot tell whose it is; the code stands in a masked field with no history
and no copy, goes only into `peerLinks.answerRequest`, is not printed and is never sent again by
itself. A code is bound to the address it was typed for: a changed address empties it and says so.
The machine the agent named is shown and goes back with the answer. The dialog, and the code with
it, goes on "Cancel", on a link made, when its card goes and when another thread or server is shown.
A session without `access:write` gets a line.

Machines this app knows (`app/link_ask.rs`, `Shown`): where the agent named neither a machine nor an
address, the dialog lists them, the best match for its words first. That one is picked once, when the dialog opens
or the first machines are there (`App::settle_link_pick`), and not where two fit equally well. The
list of links is asked for with every dialog, and before it is there nothing is linked (`lists`). An address the agent
gave is a machine only where the app reaches exactly one there; the code then goes to the app's own
addresses of it. For a machine the app is connected to it makes the code after "Link", as the dialog
"Link a machine" does (`app/link_one.rs`), and ends it whatever the answer is: the server also says
yes to a link that failed. One that is linked is answered with "Use this link", which says its access;
where an address is linked already the dialog says what it replaces. The web app asks machine and
access in two steps, here both are in one dialog. So more access than Supervised is not picked because
the agent asked for it: that stands beside the list. Another machine begins with the first access again.

## The row of tabs

`app/src/strip_view.rs` and `app/strip.rs`, as the web app's `PaneTabs.tsx`. The row of each pane
scrolls with the wheel and the trackpad; the "+" stands after it, always in sight.

- The shown tab comes into sight when it changes, and when it or the row gets another width.
  A row that was scrolled away by hand stays there until then.
- A button lies over an end that hides something. It hands wheel and drag on to the row
  (`wheel_scrolls`): without that, a tab held over it did not move the row.
- Scroll requests name a tab, not the row: `tabs` is a key that every pane has.

## Pages, and usage

`app/src/app/pages.rs` and `pages_view.rs`. Usage and the settings take the place of the
panes ("Settings beside the threads").
Issues, pull requests and workflows are tabs of a thread (`Content::Page`), one of each for a
thread; a server shows one of a kind at a time, whose state `Main::pages` has. A thread's own
starts with its project: no word in the `href` means that; `allProjects`, `onlyProject` and
`hiddenProjects` are what the user chose instead (`take_projects`, `projects_chosen`). The foot of
the sidebar and the palette show all projects.

- `Main::tab_page()` is the page of the pane that is worked for, `shows_page(..)` whether any
  pane shows it. What runs by itself (lists that are followed, answers that come late) asks
  the second; keys and what is said of "the open thread" ask the first.
- A pane that shows a page has no thread (`sync_panes` leaves it). `sync_pages` runs after
  every change of the tabs: a page that comes on the screen reads its lists, one that left stops.
- What is chosen is in the tab's `href` in the web app's words (`client/src/tabs/href.rs`;
  `note_page` writes it, `take_chosen` reads it), so it is there after a restart, when the
  closed tab is opened again, and on the way back. A tab opened anew chooses nothing, but
  workflows go on as they were left: a file may be half written.
- Unlike the web app there is no Back and Forward through what was open: no buttons, and
  `navigation.back` and `navigation.forward` are no commands here, whatever keys the server sends
  for them (`shortcuts::left_out`). The settings and the usage have a cross and Escape, a page has
  "Back" at the foot of the list, which goes to the thread left last (`app/going.rs`, `Trail`).
- Picking another server on the workflows page closes that tab
  here and opens it there; a server that is removed takes its tabs along.
- A tab of a kind that cannot be read is left out, not the whole layout as in the web app.

`client/src/usage.rs` sums one environment's answer and words the
numbers (recorded from the web's own code by `tests/upstream/usage.mjs`);
`app/src/usage_view.rs` and `usage_chart.rs` draw the page and its chart.
The chart's box follows the pointer (`tip_at`, the web's `positionTooltip`); its height is
counted from its lines, not measured (scene `usage-pointed`).

- The web asks which agents may be read before it shows anything; the answer is
  saved on the server as each provider's `usageAccess`.
- A read of a period has up to three steps, one after another (`app/usage.rs`, `Step`): what the server saved
  (`provisional`), what it reads now, and the sources it was still busy with (`awaitRefresh`). It ends with the first
  answer in which no source is `refreshing`, so an older server is asked once. The first step is left out when the
  page has figures of that period, and after "Refresh". Figures that are to be replaced are faded as in the web app
  and "Refreshing…" stands beside "Spend", where it moves nothing; after a failed read they stay, faded, with the
  reason above them, but not when the session may not read them. Unlike the web app the page does not say
  `maxStaleMs`: it would show a minute's old figures without a mark.
- Under it the details card and the buttons of the corner stay drawn, as under the settings
  (`Main::pane_page`, not `Main::page`). Without the card the conversation was wide there, and slid back for a
  third of a second when the usage closed.
- It stands in the place of the panes as the settings do (`usage_view::view`, `Main::panes_covered` is true for both),
  and only one of the two is open: opening one leaves the other. Escape, Back, the cross and the key that opened it leave
  it, and so does what is opened from the list of the threads (`App::leave_settings_for`). The keyboard goes to the page
  when it comes and to the message field after it. (Refurnish gives it back to what opened the page, and its Back is the
  browser's.) Its dialogs lie over the whole window (`usage-overlay`). Under 768 it covers the list too.
- It is one page, as refurnish's: the limits, and under them "Spend", with one period and one refresh for both. Cost or
  tokens is chosen beside "Spend"; the shortcuts of the three bring their part to the top. A kept metric "limits", from
  when these were tabs, is read as cost. Unlike refurnish every window of a provider has its row at once (there a press
  folds out all but the one that runs out first), and the filter by provider, the sums, and the table by model or day stay.
  The refresh is off while the limits are read, not while transcripts are counted, which may take minutes.
- The limits pool every login of a provider:
  `client/src/usage/pools.rs`, recorded from the web's code by
  `tests/upstream/pools.mjs`; drawn by `app/src/usage_limits_view.rs`.
  A login's part of a bar opens a pop-up (`app/usage_segment.rs`, `usage_segment_view.rs`):
  under a resting pointer, or when the keyboard comes onto it, a hover card, after a press a
  popover that takes the keyboard and goes when the keyboard leaves it.
  One of several parts that is less than 72 points wide has no words, and its pop-up tells them
  (`SEGMENT_LABEL_MIN_WIDTH`). Refurnish's bar is at most 472 wide, so eight accounts never have words there;
  ours is up to 720, where eight parts of 86 have room for a share but not for a name. So the names of a
  bar stand only where all of them fit (measured; none asks for more than 99, refurnish's 9em), and the
  banked credits only in the room that is left. The mark of the pace is two notches at the edges, as a line
  across lay over the words.
  Unlike refurnish and T3, every account's reset is told without a pointer (`Resets`): in the parts where all of
  a bar's fit there, else each under its part, and where the parts do not name their accounts (or one is narrower
  than its time) in a list under the bar with names and shares. A window that has not begun has no time, and nothing is said of it.
  These times and those of the details card go down (`app/limits_clock.rs`): one wake at each full minute, and only
  while one of them is on the screen of a window that is seen. 
  A window that names a reset in the past (`Window::drawn`) is drawn as reset, "checking…", or "not read yet"
  where nothing reads it again by itself (`Checks`), and counts as not used in the pool, the details card and the
  panel; also where it was read since, as the provider had not reset it by then. What decides something (the
  low-limit row, the queue after a limit, the choice of an account) takes the reading as it is (`pools::as_read`);
  the row only says that the reset has passed. A server with `limitsReadAfterReset` sees to its own accounts and is
  asked only after 90 s, once; an older one is asked for those accounts after 0, 15, 30, 60, 60, 120 s and then each
  5 min, only while the page is seen. Accounts of sources have the same ladder on every server, or each 5 min
  where there is a hub, as asking for them reads every account of the machine. A connection or a network that comes
  back makes the next one due, never within 15 s of the last. Under a provider the page says which account a refresh could
  not read (Claude, Codex and accounts of sources; the others tell limits only with a turn), and from when a
  reading older than 30 min is.
- The thread list has a row at its foot while the lowest limit of all paired servers is at a fifth or
  less (`app/low_limits.rs`, `low_limits_view.rs`; what counts is `limits::tightest`, recorded by
  `tests/upstream/details_limits.mjs`): "Claude session", the share and the time until the reset. It
  opens the Usage page at its limits; "Hide until it resets" is kept in `hidden-limits` of the app's
  folder. There is no notice over the message field any more, nor its "Switch to".
  Its cross has a place of its own, so the figures are read also with the pointer on it. Its room (always 36
  high) comes and goes only while the pointer is not at work in the thread list and no menu of it is open
  (`low_limits::Room`), or a server's answer would put another row under a press: until then a new one waits, and
  one that is over leaves its room empty. Still for 5 s, a key, or another window in front: it is not at
  work; a wheel or a held press is work. Right after the change the list takes no press (`Guard::foot`).
- `/usage-limits` is the app's own command where something is known of the provider's
  limits (`app/limits_panel.rs`, `limits_panel_view.rs`; accounts from
  `client/src/usage/pools/panel.rs`, recorded by `tests/upstream/limits_panel.mjs`):
  the limits open over the message field and nothing is sent. It is there too where the thread's
  own account reports nothing and has no models (`panel::offered_to`), and shows the others then.
  An account that is signed in here goes by its own name there ("Claude · Work"). A reset credit is used on the
  Usage page only: its button there goes to that page, which asks once it is known whether the
  session may (`App::wish_credit`); where it may not, the login's pop-up opens and says why.
- Which account counts is `Main::usage_account`: another provider chosen for a
  started thread counts only once a message has handed the thread over.
- The access question needs the session's scopes,
  which only `GET /api/auth/session` says (`Source::Own`). A login's card in the
  settings has the switch that changes the answer. Both give access, so: the
  login is in the key of what is pressed, each entry is made when it is sent,
  one write at a time, and no write is repeated after a broken connection.
- A model's row opens its details (`app/src/usage_model_view.rs`), where "Set price" always
  stands; the list
  "All providers" leaves providers out of every figure.
- Own model prices and mappings (`app/src/app/usage_rest.rs`,
  `usage_rest_view.rs`): what a field takes, what the table says and what a
  save sends are in `client/src/usage/prices.rs`, held against the web's code
  by `tests/upstream/usage-prices.mjs`. One save at a time; after a broken
  connection the edits stay and nothing is sent again by itself.
- Period, metric and left-out providers are kept in this device's preferences
  (`client/src/usage/kept.rs`).
- Several machines (`app/src/app/usage_many.rs`, `usage_many_view.rs`): the
  header chooses which machines the page counts; each machine's own screen reads
  its usage and the page adds them up (`usage::merge`, `pools::read`, recorded
  from the web's code). A machine that did not answer is named above the sums and
  never counted as zero; while a newly chosen period is read, the old sums stay,
  marked stale. A machine
  is pinned from its row (kept among this computer's preferences as
  `pinnedEnvironmentIds`; removing the machine drops it). One pin counts in
  every list of machines (`app/pins.rs`, `pin_view.rs`): here, "Run on" of a new
  thread, the settings' saved machines (under "Pinned" and "Other
  environments") and load balancing.
  An open list keeps its order until it is opened again. The pin shortcut
  (`thread.pin`) pins the row that has the keyboard, here and in "Run on".
  The sidebar's filter by machine lists them first too. The web's settings scope
  picker has no counterpart here.
- A new thread that waits for its machine to be chosen is looked at in the same
  press, by Return and by the button alike (`composer::sends`), not left to the
  next wake of the window. B3-19 (Return sent nothing) is not reproduced without
  a screen: the tests of it passed before this too.
  A send that waits is looked at in every pane on the window, also of another
  server, so a press beside loses none (`App::spread_tick`). With the keyboard
  elsewhere it starts on the machine it was written for, if that one may be
  taken: to move it would take the keyboard from whoever works beside it. One
  whose new thread is in no pane any more is let go, and says so.
- A new thread that load moves keeps the model that was shown, with every option
  (`Draft::brought`). Its access is that of the machine it goes to, by load and
  by hand; only one the person picked for it goes along, as in refurnish
  (`composerRuntimeMode ?? defaultRuntimeMode` of the draft's environment). But a
  send that waits for the choice of a machine runs with no more than the field
  showed as it was pressed (`Main::keep_access_within`); a narrower access counts. It
  is not sent before that machine has told its settings. A machine is
  taken for it only if it has the account and the model; the web app looks at the
  account alone and starts with another model where that one is missing. After
  "Run on" by hand the other machine says its own model, unless one was picked
  (`seedDraftModelSelection`).
- "Apply to" of the price dialog chooses the machines written to, starting from
  the page's choice. Each is written over its own connection, answers for itself
  and only a failed one is written again ("Retry failed saves"); after a lost
  answer it says so, never "failed". A machine that is not connected is named as
  offline. While such a machine is chosen its prices are unknown and the cells
  say "Unavailable", as the web app's do.
- "Edit prices" is the last entry of the environments menu, as in refurnish.
- The price fields offer the model names seen in the sessions of the chosen
  machines, behind a button beside the field (the web uses `datalist`s).
- A banked reset credit is redeemed after a question, once (`app/usage_credit.rs`).
  "Use reset" stands in the pop-up of an account's part; a dialog asks, which hears no press
  before it has stood for longer than a double click, and what came of it
  stands under the bar it was asked from (`usage_credit_view.rs`).
  After a refusal that is known to have used nothing (`client/src/usage/credit_refusals.rs`,
  by its exact words) it can be pressed again at once.
  After an unsure answer the login (driver and address; without one the machine,
  instance and key) waits on every machine. The list is kept on disk
  (`credit-locks.json`) and opens only on a person's refresh that reads that
  login, anywhere, a minute after the redemption ended.

## Provider instances

- Settings, Providers adds an instance in the web app's three steps, edits the
  shown one (name, colour, its driver's settings, variables) and removes or
  resets it after a question (`app/providers.rs`, `providers_view.rs`; the
  drivers and their fields are a table in `client/src/providers.rs`). A test
  adds a second Claude account with a secret variable to a real server and runs
  a turn on it.
- The page is one list, and a press opens an instance in its place, as a step
  (`State::provider`; None is the list). Every opening of the page clears it, so
  what leads to one instance calls `show_provider` after `open_settings`. The way
  back is `App::leave_provider_on`, also for the page about another machine. The
  switch stands in the list only, as in refurnish. The sign of a version is not a
  button there (refurnish opens a small window): the update is on the
  instance's page.
- A typed secret is in its secure field, then in one `Call` marked `private()`
  (not printed). The app keeps the redacted entry until the answer, and shows
  its own words when a refusal repeats a secret. A secret is saved by Return,
  "Save" and by every way out of its field, as the web app saves it on blur. A
  quit asks first when a typed one cannot be sent, and waits (500 ms at most)
  until what was sent has been written to the connection; a refusal that comes
  after the quit is not seen.
- While a change with a typed secret is unanswered, the next change of that
  instance waits, is made on the entry the server then has
  (`providers::rebase`), and is dropped, saying so, if the connection broke or
  the settings were closed. Nothing is sent for an instance being removed.
- "Models" of the shown instance: show and hide, all at once, favourites,
  order, filter, add and remove an own model (`client/src/provider_models.rs`,
  compared with the web app's code; `app/provider_models.rs`,
  `provider_models_view.rs`). What is hidden, the order and the stars are shown
  with what is still on its way; an own model is part of the instance's entry.
  The pencil of an own model opens its name and options (`client/src/model_editor.rs`,
  compared with the web app's code; `app/model_editor.rs`, `model_editor_view.rs`);
  the editor stays until the server has what was saved. The web app also moves
  favourites a browser kept into the settings; this app never kept any of its own.
- A Codex the server installs (`config.setupMode` `managed`, `client/src/codex_setup.rs`, compared with the web
  app's code; `app/codex_setup.rs`, `codex_setup_view.rs`). Its "ChatGPT account" card installs before it signs in,
  shows the download, cancels it, offers "Update Codex" and "Use existing CLI"; "Runtime" shows the three paths the
  server chose, read-only as in the web app. "Connect a ChatGPT account instead" in the add wizard adds an account.
  As in the web app, an instance on the existing CLI has no switch back: an account is added instead.
  Not built: installing the CLI for the existing way (`ProviderSetupSection`, `provider.install` for other drivers).
- A session without `providers:manage` is told so ("Limited permissions"): "Add provider" and the sign-in card are
  not drawn, the switches and the fields of an instance are shown and off, and "Usage providers" has no buttons.
  Text generators have no "Add generator" and no menu, their switch is shown and off. Models are not locked as a
  block: favourites, order and what the picker shows need only `settings:write`; a model of one's own needs the
  right. A dialog or question open when the "no" arrives is closed. The answer is asked again when the settings
  page opens and after a reconnect; the old one holds until the new one is there.
- "Usage providers": the hubs and HTTP sources of `usageLimitSources`, added in the web app's two dialogs and
  removed after a question (`client/src/usage_sources.rs`, the ids compared with the web app's code;
  `app/usage_sources.rs`, `usage_sources_view.rs`). The key is in a secure field, or read from a secret provider,
  and goes with the dialog. As in the web app a source cannot be edited: add its address again.
- "Text generators" under the providers: add and edit in two steps (check the
  service's model list, then pick it for titles, commit messages or voice
  cleanup and test it), switch, remove after a question, list and refresh the
  models (`client/src/text_generators.rs`, compared with the web app's code;
  `app/text_generators.rs`, `text_generators_view.rs`). Unlike the web app, the
  second step opens only once the server has saved the generator, and a form that
  is cancelled during the check saves nothing. A typed key stays in its masked
  field until the server said it is saved, so that a failed check sends it again.
  The model pickers there are plain lists by provider, without the model
  picker's favourites and search. The key can be read from a secret provider.
- "Or choose from ACP Registry" in "Add provider": search, have the server
  prepare the picked agent, add it under its name and open its sign-in on its
  card (`client/src/acp_registry.rs`, compared with the web app's code;
  `app/acp_registry.rs`, `acp_registry_view.rs`). The web app's sign-in is a
  step of the dialog instead. "Enter manually" types an official agent in by
  its id; "Local ACP command" adds an installed program. The card of an agent
  has its settings and, for a program, its arguments. An argument row is matched
  by its value when the list changes elsewhere. Unlike the web app, the dialog
  has no variables for a local program (they are added on its card: the rows are
  tied to the card), no field of a card shows a lock of the policy's
  `lockedInstanceFields`, and there is no list of their sessions.
- An agent of the registry has its own icon wherever a provider has its sign
  (the registry's list and the picked agent, the providers' settings, the model
  picker and the composer, the @ menu's models, the sidebar, the command
  palette, the card at a glance), in the colour of the text around it. The
  general sign stays while it is not here or cannot be drawn
  (`client/src/acp_registry.rs` for the address, compared with the web app's
  code; `app/favicons.rs`, `agent_sign.rs`). The app fetches it itself, as the
  web app does, since the server only names it: https on the registry's host
  alone, no redirect, no cookie or token, 512 KiB at most, and only once a sign
  is drawn. Unlike the web app, one that failed is asked again at the next start
  and not before, and one over 24 KiB is not kept on the device. Rows of
  subagents and of a thread's forks keep the general sign.
- Install and update are under "Installing an agent's program". Not built here:
  per-project overrides.

## Keys, notifications, "looked at"

- The thread keys (`client/src/keyboard.rs`) read the server's `keybindings`, so
  the user's own apply. ⌘K goes to the sidebar's search: there is no command
  palette.
- While the modifiers of the `thread.jump.N` keys are held for 200 ms, each row
  shows the keys that open it, numbered in the order the jump goes by (with
  several servers, the one list), draft rows first as there. Over a focused
  terminal none show. Not tried with a held key on a Mac.
- When to tell of a thread (`client/src/alerts.rs`) is checked against the web
  coordinator's own code (`client/tests/upstream/alerts.mjs`). Off until chosen
  under Settings, General, as there, the in-app toasts ("Open thread", while the
  window is looked at) among them. The two sounds are the web app's files
  (`app/assets/`, their licence beside them), played by the app (`app/chimes.rs`)
  in "Sound only" and "Notifications with sound", looked at or not; the system's
  notification is silent. Not heard by a person yet.
- macOS posts only from the `talia.app` bundle (`scripts/mac-app`), after the
  user allows it; `cargo run` can post nothing. Not tried on a Mac with a
  person at it.
- `client/src/activity.rs` sends what the web app's activity reporter sends, so
  the server fetches the open folder while the window is looked at.
- The mark that says a thread was seen (`client/src/threads/visit.rs`): one
  that is refused for want of a right is said again only after a newer answer or
  over a new connection, another failure after 2, 4, 8, 16 and 32 s and then no
  more. Before (finding 284) a login that may only read sent it some sixty times
  a second.
- The same elsewhere: the streams of terminals, preview events and devices are
  `Follow::retrying` (a server's failure waits longer each time, up to 30 s), and
  one that is refused is not followed again over this connection
  (`Main::after_reconnect`). A refused list of preview tabs, machine load or
  session check is not asked for again with every change of the view. What never reached the
  server was not refused (`Main::ended_with`): it is asked for again as before.

## One list for all servers

At start every saved server is connected (`App::connect_others`), after the shown
one, one after another; a vault that refuses one is not asked for the rest. Each
has a `Main` of its own, kept aside (`Main::aside`): its list is followed, no
thread is opened. The sidebar draws the rows of all of them as one list
(`client/src/shell/across.rs`, held against the web app's own partition and sort).
Notifications and the Dock number so count every server.

No state moves between the `Main`s (`app/src/app/one_list.rs`). A press on a row
opens the thread in the window's row of tabs (`App::open_there`). What a row can do besides
(its buttons, its menu, the rename field, the questions before a removal and the
custom snooze) runs on the `Main` of the row's server without showing it; a press
that cannot be sent fails there at once, and `App::bring_notices` says it on the
screen. The project filter is over every server's projects, and a pick takes
away what another server had picked; each server still keeps its own file of it.
The search ranks titles over all of them and asks each server for its own
messages. Which shelves are open, the search text and whether the sidebar shows
stay when another server is shown. With one server nothing is different.

With more than one server the projects of one repository are one, as the web
app groups them (`client/src/shell/groups.rs`, recorded from its
`buildProjectGroups`): in the list of projects, in rows' project names and in the
palette. `thread.next`, `thread.previous` and `thread.jump` go by the merged list,
a folded shelf left out. The palette lists the threads and projects of every
server, finds a thread by its server's name and searches the messages of each;
a row of another server is a `Command::There`, which shows that server first.

Not yet: with one server two checkouts of a repository are two projects (the web
app joins them too); the web's pinned and archived
projects and server filter; a group's settings page is the one project's; "New
thread in" takes the shown thread's server or the group's own; "Send and go to
next" and "Back" stay on one server. Message matches of several servers are
taken in turn in the sidebar (the web app's own order is not checked).

## Recent searches

The empty search field offers the last searches and "Clear search history" in place of the
threads, while the field, a button beside it or the list has the keyboard
(`app/src/app/search_history.rs`, `find_view::recents`; `client/src/search_history.rs`, held to the
web's own `searchQueryHistory.ts` by `tests/upstream/search-history.mjs`). As the web app keeps
them: ten, the newest first, each once, one list for the device whatever server found what, in
`thread-search-history.json`; only the typed words. Words are kept on the cross, on Escape, on
Return that opens or finds nothing, and on opening a result, not while typing. Arrows light a line
and Return searches for it again; Escape on the list leaves for the message field. A list that
cannot be written is held until the app is closed.

What surprised: an element that goes away with the keyboard on it says nothing of losing it, so
"Clear search history" puts that right itself. The kit's clear button is no stop of Tab, so the
field's cross is a button of our own in its trailing slot (the workflows filter still has the kit's).

Not checked: no picture was taken (narrow and large text are held by tests); two windows of one app
see each other's searches only when the field gets the keyboard anew.

## Dictation

`client/src/dictation.rs` and `dictation/` (the calls, the live stream, the
samples, where the transcript goes, the microphone), `app/src/app/dictation.rs`,
`app/src/dictation_view.rs` (the button, the live words, Settings → Voice).
`client/tests/upstream/dictation.mjs` records the web app's own code.

- The microphone is open exactly while the button says "Stop voice input".
  Stopping, sending, another thread or server, a settings page and a closed window
  close it, and the tick closes it for anything else the open screen does not show.
  On macOS the system's question comes first; nothing is open until it is allowed.
- The button is 32 wide in every state, because Send stands beside it.
- The words so far stand in the message field while its draft is empty
  (`app/dictation/live_words.rs`, `dictation_view::in_field`), else in a box over
  it; comments always have the box. They are a drawing in the field's place: the
  draft does not have them, and what is sent is read from the draft, which gets
  the final transcript. The field is pinned over their height and has no
  placeholder and no caret meanwhile. Rune plays no entrance for what no key or
  press caused, so the fade is reckoned from the clock and drawn at 30 pictures a
  second, only while a word fades. One text with coloured ranges, not a box a word:
  lines break as in the field and right-to-left words keep their order. With
  reduced motion the words are there at once (refurnish shows none).
- Words stay with what they were said for. If an agent has asked or a question
  has gone meanwhile, they are kept there or with the message, and not sent. A
  send that waits for them is dropped if an approval has appeared since. Return
  while recording never approves anything.
- `app/src/microphone.rs` records through Rune's live input stream
  (`AudioInputStream`; its `Recorder` only writes files). macOS: AudioQueue.
  Linux: PulseAudio or ALSA, loaded when first used, so the build needs no sound
  libraries.
- The web app asks for consent once. Here too: the server's own engine on this
  machine needs none; a provider is chosen on Settings → Voice.
- Only `host()` gives the app a microphone. Tests and pictures have made-up ones.
- talia's server has no speech engine and cannot be pointed at a stand-in
  provider, so a transcript has only come from a stand-in in the client's test.
- Not tried: a real microphone on either system, macOS's permission question.
- Settings, Voice lists the server's speech models where the server says it has
  the engine: download (then chosen, as the web app does), cancel, use and delete
  after a question. The list is asked again every second while one is coming. A
  press with no model leads there. A change with no answer may have been done.
  Tried against a scripted server only.
- Language and microphone are this device's (`dictation/device.rs`,
  `app/src/voice_device_view.rs`). A chosen input that is gone gives way to the
  system's. The list of inputs is Rune's; only the app itself asks for it, and
  no real one was listed or opened by a test. Languages the table has no name
  for are shown by their code.
- Microphones are kept in the person's order, as the web keeps it
  (`client/src/dictation/order.rs`, held to `microphoneOrder.ts`): the first
  that is there records. "Test microphone" records ten seconds and plays them
  back, on this device only (`app/dictation/mic_test.rs`,
  `voice_mic_view.rs`); the microphone is closed when the page is left or
  another one is preferred. Rows move with their
  buttons or by their handle (Escape puts a dragged one back). No real
  microphone or speaker was used by a test. "Refresh microphones" says what
  came of the look and when (the list answers at once, so nothing else would
  move), and is off, saying why, where there is no list to ask.
- A provider's key is saved and removed from the same page
  (`dictation/keys.rs`, `app/dictation/key_form.rs`, `voice_keys_view.rs`). The
  server keeps it and never gives it out; the app holds what is typed only while
  the dialog is open, does not print it, empties the field as it sends and
  sends it once. Add, Change and Remove are off, with the reason, without
  `settings:write` (as the session check says; not asked yet counts as off) and
  where a policy locks `cloudSpeechCredentials` or that provider's key; both are
  checked again on send. What came of a key waits while no server is shown.
  "No connection", "not allowed" (401, 403), "refused" and "no answer" (it may
  have been done) are said apart, never with the server's body. The outcome of a
  save is told also after the page or the server was left. A first key also
  chooses its provider, as the web's "Save and enable", unless another was
  chosen or a dictation started meanwhile; a removal asks first. Not built: keys
  named in a secret vault (a saved one is replaced, and the dialog says so),
  OpenRouter's sign-in and model picker. Tried against talia's server with
  made-up keys; the refusals and the policy only with stand-ins.
- The server's engine (`app/dictation/engines.rs`, `voice_engines_view.rs`):
  streaming, hardware, unloading, "Unload now", a model file already there, and
  "Test model", which records, shows the words and stops by itself after a
  minute. Leaving the page or the server closes its microphone.
- The model browser (`client/src/dictation/browser.rs`, `voice_models_view.rs`)
  is held to the web's own code over talia's catalog: search, languages, four
  orders, "Downloaded only", badges, the server's benchmarks. The person's own
  language is the system locale's. The choices are forgotten with the page.
  Differs: a download is a line of percent, not a bar; badges have no icons.
  "Model memory" is asked for while the page is open (no Advanced fold here).
  All of it was tried against a scripted server only.
- Not built: the web's setup window, the level line over the field, the
  shortcut, the button's context menu.
- A waiting send that is dropped says why. Pairing the server again keeps the
  words still being written: the old connection is held until they are there.

Page Voice also holds "Your dictionary" (this device; other spellings; at most 100 words) and the
switches translate (only where the server's model translates), silence filtering (off for OpenAI)
and filler words; all go with each recording. Spellings are not brought to one Unicode form, as the
web app does. The dictation shortcut's mode (Auto, Hold, Toggle) is chosen there too.
"Clean up transcripts" (off until switched on, on this device) sends the transcript, at most 3 x 1024
characters of the draft around the cursor, the dictionaries, the instructions (built in, or one's
own) and the correction cue to the server's `post-process` route; "Skip cleanup" adds the words as
heard. The draft is the one of when the recording began, as are the consent, instructions and
cue. A dictated comment on a quote is cleaned the same way. "Use a separate cleanup model" and
its model and effort are a setting of the server, shown locked to a connection that may not change
settings.
Missing: raw audio.

Under it stands the "Shared dictionary" (the server's `speechProjectCustomWords`), and with a
project picked in the page's head the "Project dictionary": it shows the server's list until the
project has its own, the first change gives it one, and the arrow beside it gives it up. The list
is sent whole, so of two people who change it at once the later one wins, as in the web app. "Your
dictionary" cannot be changed under a project, and the shared one not while the server is out of
reach. The shared card is drawn only once the server's list is read: with settings not there yet,
from a server without the setting, or with an entry of an unknown shape, nothing may be sent, since
it would replace everybody's words. Missing: the web app's other locks on this page (managed policy,
a connection without the right to change settings, device switches under a project). The server
refuses such a change and the refusal is shown.
- "Raw audio" (Settings → Voice, off until the person turns it on, this
  device's): where the next message's model takes audio, the button records
  "recording-<ms>.wav" (`client/src/raw_audio.rs`, the web's bytes) and attaches
  it; no transcription service gets it. The first dictation to such a model says
  so once. The file is a draft's file: on disk here until sent or thrown away,
  and uploaded to the thread's server like any other. Its chip is a player
  with the web's waveform and length (`recording_view.rs`; one plays at a time,
  on this device). A voice message in a sent message is the same player in
  place of a file card: its sound is fetched as it is shown when it is a minute
  or less, else when played, and its time opens the file. Other audio files
  stay cards (the web plays those in place too), and in a message being written
  the time opens nothing.
- Of every attached file, not only a recording: thrown away (its chip, a
  stashed or discarded draft once it cannot come back, a deleted thread, a move
  to another machine), `attachments.delete` takes the server's unclaimed copy,
  unless a draft, the stash, a waiting message or an undo still holds it; a
  delete the server does not confirm is silent, as the web's is
  (`app/dictation/raw_audio.rs`). A file of which only the server's id was kept
  over a restart is not deleted by a move or an undo, and never goes up as an
  empty one: it says to attach it again.
  A stashed file taken up again is sent anew only if the server no longer has
  it (`assets.createUrl`). While a queued message is edited the microphone
  writes words; a recording under way ends first. It also ends into its draft
  when a link replaces the draft (and goes with it), the window is closed or the
  app quits, and it keeps the
  automatic choice of a machine where it is. Other than the web: a thread left
  while recording keeps the recording, and it stops at the 50 MB a file may
  have. No real microphone was used.

## Reading aloud

`client/src/read_aloud.rs` and `read_aloud/` (the words a voice is given, the
choice, the requests), `app/src/app/read_aloud.rs`, `app/src/speaker.rs`,
`app/src/read_aloud_view.rs`. `client/tests/upstream/read_aloud.mjs` records
the web app's own code.

- One reading in a window. It ends when its thread is in no pane, under the
  settings or a page, and when the server is put aside.
- The player takes a whole recording, so a server's speech is asked for in
  pieces of 2,000 characters, one ahead of the one that is heard. A piece that
  was fetched ahead and never heard was still paid for.
- Changing the speed of a recording changes its pitch: Rune's player resamples.
- Only the app itself has a speaker. No sound has been made by any test, and
  none has been heard on a real device.
- Not built: the word being said is not marked in the answer, emoji and formulas
  are not said as words, no local model, no waveform, no preview of a voice.


## Old servers and old agent programs (row 71, slice 1)

`client/src/updates.rs` (rules, recorded from upstream's code by `client/tests/upstream/updates.mjs`), `app/src/app/updates.rs`,
`updates_view.rs`, `updates_scenes.rs`, `app/tests/it/updates.rs`.

**What exists**: a server older than `APP_VERSION` (kept equal to `talia-web`'s `SERVER_VERSION` by a test) is said in a card of the
window of the arrow (below) and on the About page, which is now shown. A server that updates itself is updated by a press, with the stages, the desktop
app's question, and the way back through `subscribeServerLifecycle` (the new version, the launcher's reason, or after 32 minutes a
sentence). One that cannot gives its command to copy, only for a known `serverInstallation.kind` of upstream's (else "Update the server on its machine."). The button says why it cannot be pressed (no connection, no right, an installer running there). A provider's page has its version card (update, install, reinstall, progress,
failure with the last lines of the output, the command by hand) and "Update all"; the sidebar has the pill of running and finished
updates. Nothing starts without a press; the words beside it say what restarts and how many threads run.

**Beyond the web app**: the restart and thread count beside the buttons, the installer's output as plain text with its start and end (the web app shows only the message), the reason beside a disabled button, the wait for an installer before a restart, a lost connection said as "may still be running", and 500 ms before the desktop question takes a "yes".

**A server of another protocol version** (`OutdatedServerUpdateAction`): the web app asks the old server all the same, in the
old protocol. The app does not speak that, so nothing is asked of it: `updates::unasked` gives the update over SSH where the app
has started the server, else the command to copy, in its row and in the account's list. An app that is the older one says
"Update this app" and opens About. The run over SSH is not failed by the connection that stays blocked, only by its deadline.

**Missing**: release notes of a server, the desktop track switch, the composer's banner for a
running or failed server update, the version row of Sharing & access, an update button in the providers' list rows.

**For the successor**: talia's own server advertises no `serverSelfUpdate` and no `serverInstallation` (the coordinator was asked for
`{"kind":"talia"}`). The state is per server (`Main`) and goes over when a server is paired again (`take_over_updates`); the
deadline also runs for servers that are not shown (`app::updates::tick`). `Main::note_time` is the clock it reads, so a press in
its views notes the time first.

## Installing an agent's program (row 72)

`client/src/updates/install.rs` (rules of `ProviderSetupSection.tsx` and `CodexSetupSection.tsx`, tested by hand: they stand inside
components), `app/src/app/updates/install.rs`, `app/src/updates_view/install.rs`.

**What exists**: on a provider's page, the "Runtime" card: install, update or reinstall by a press, the download's bytes and steps,
cancel, what the server says of a failure, a refused call's reason, "Retry setup status", and "Remove downloaded runtime" after a
question whose "Remove" waits 500 ms. The question names the program and the providers that run it: the server has one downloaded
runtime for all of a kind. While a question about an update or a removal stands, the app's shortcuts do nothing (Rune gives the
window's key handler every key, also beneath a modal). An installation that runs is followed after its page is left, also over a
new connection, and holds back the server's update; nothing is installed while the server updates. A Claude or Codex installer's
command and the path of the program that is there are written on the card. A ChatGPT-mode Codex has its own "Install Codex" and "Update Codex" (the web app installs from the connect button).

**Outside the settings**: `updates_view::install(look, main, instance)` draws the card (or nothing);
`main.watch_installs(instances)` says which providers that page shows, and an empty list when it closes. The question before a
removal is drawn by `updates_view::dialog`, which only the main window's page calls.

**Missing**: the welcome's button (with the welcome). An installation started before this app opened, of a provider whose page is
not shown, does not hold back the server's update. The removal question does not count the threads that run on the program, two
servers of the same name are not told apart in it, and the server's update button does not look for installations of providers
whose pages were never open.

## Tabs and panes

`client/src/tabs.rs` and `tabs/` are the web app's `layoutModel.ts`: columns of
panes of tabs, sizes, launchers. Its answers are recorded by `tests/upstream/tabs.mjs`.
`tabs/kept.rs` keeps the layout and the last 20 closed tabs in `tabs.json`.
`app/src/app/tabs.rs` is the state, `tabs_view.rs` the strip, the new tab and the menu.

**What talia does otherwise, on purpose** (`client/src/tabs/sides.rs`): tabs are those of one
thread. `Layout::settle` makes it so after every change, whoever made it and also for a row that an
older version saved, so no caller has to keep the rules itself:

- A side is a pane with one conversation and windows of that thread. A second thread gets a side
  of its own. A thread that is chosen takes the place of the one in the front side.
- What leaves the screen with its thread is kept in `PutAway::sides` (its tabs, those below, its
  panel, which one was in front) and comes back with it. A new tab is not kept.
- The side panel (`Workspace::panel`) is one for the window, the last column, of the thread one
  works in. It follows only once a press has ended (`hold`): nothing moves under the pointer.
- Closing the conversation closes the side: its windows are put away with it, none is ended.
- There are no slanted tabs of threads; `Hold::Ghost` is only read from old rows.
- Moving (`move_windows`, `let_go`) changes only the tab. What a window holds is kept by its
  thread or id, never by its pane.

What else holds:

- The open thread and the tab with the keyboard always go
  together: whoever opens a thread ends in `Main::switch`, which gives it a tab
  (`show_tab_of`); whoever changes the tabs goes through `rearrange`, after which
  the thread follows. Do not set `selected` anywhere else. `put_away` is the one
  place where a thread is left, `leave_thread` leaves it for none.
- Settling, snoozing, archiving and deleting close the thread's tab
  (`close_thread_tab`), as the web's `closeLayoutThread`.
- A thread that is gone from the list loses its tab, also one that went along with a
  deleted one or was deleted elsewhere. A new thread in its project takes the place
  of the last tab; the web app shows an empty new tab there.
- A side chat has no side as a thread: it opens its thread, with itself in the panel.
- `mod+w` closes the shown tab of the pane with the keyboard.
- The client follows several threads: `Action::OnScreen(threads)` (sent only while
  there is more than one pane), answered in `View::beside` by id; `DetailsOf` and
  `LoadOlderOf` name the thread.
- Not built: "Copy
  link" and the like in the menu, "No project" in the launcher, the parent's back link.

- A tab's menu (`tabs_view::entries`) is the web app's for a tab of a pane
  (`showLayoutTabMenu`): "Open in main view" of a side chat or subagent, "Keep open",
  "Rename" of a device and "Copy path" of a file first, then what moves and closes
  tabs; a thread's tab has these inside the thread's menu, with its "Copy link".
  "Close to the right", "Close all" and "Duplicate" are not in it: the web app has
  them only in its pop-out window and beside its pull request and issue pages.
- Not built: "Mute tab" (the web app's needs Electron's audio; the server's browser
  has no call for it), "No project" in the launcher, the parent's back link.

Side by side. `lib.rs` `panes()` draws `Main::pane_columns()` (columns with their
shares, panes with theirs) with a gap of 4 on each side of a border; `tabs_view::strip`
is drawn for each pane, `top` says which of them has the window's corner.

- "Split right" and "Split down" in the menu of a conversation's tab, and the keys
  `layout.splitRight`, `layout.splitDown`, open a side with nothing in it, for a thread to be
  chosen. A window's tab has "Move to side panel", "Move to tab" and "Move below the chat" there.
- A pane gets the keyboard from any press in it (`claims`), before the press does its
  work. An answer or a stream in a pane never takes the keyboard.
- The things that `tx` names are named by pane: `Main::scroll_key()`, `keyboard_key()`
  and `composer::focus(main, tx)`. Do not write `tx.focus("message")`.
- The details card stands beside its conversation while the panes are one column and the
  window is wide enough (`panel::FITS`); a terminal under it stays at full width. Side by
  side, or in a narrower window, the button and its key open it over the window
  (`panel::floating`). Which pane it is about: `Main::card_pane`. In a pane narrower than 500
  (`NARROW`) the choices under the field are signs without words.
- The message field keeps 140 points (`composer::FIELD_LEAST`, the side chat's too): where
  its buttons leave it less, they go under it, at the right (287). The web puts them over the
  field's top right corner and lets the words run around them; there is no such flow here.

- "Fill the window" (menu, or `layout.fill`) is kept by what the tab shows, so each tab of a
  pane fills or not by itself; "Show every pane" ends it. The keys between panes do
  nothing while a page covers them.

Surfaces as tabs (`app/src/app/companions.rs`, `app/src/app/right.rs`, `app/src/surfaces.rs`).
The side panel is a pane as the others. A pane whose shown tab is a terminal, diff, file, tree, pull
request, issue, page, device, side chat or the linked items is a pane on that thread that
draws this instead of the conversation: `Main::held()` and `surface()` say which,
`thread_id()` is its thread, `pane_of(thread)` stays the pane with the conversation.

- The tab is the layout's; what it shows is kept by its thread, file or own id, not by the
  pane: the diff by thread (`changes.open`), what is read, typed and looked for in a file by
  folder and path (`file_tools`), a comment being written by thread (`review.writing`), a
  side chat by its id. So nothing is lost when a tab moves, is put away or its pane goes. In
  the `Pane` is only what is about the room: the page and the device it watches, the file
  it shows, whether the tree covers that. The filter of a tree is one for its folder.
- `Pane::held` changing is what starts and ends things: `follow_turned` calls
  `follow_surface` in each pane that shows something else than before. What asks the server
  for a tab belongs there.
- Where one opens: a tab that is there is gone to; else where Settings › Layout says
  (`State::usual`: things in the panel, terminals below). Chosen in a new tab it takes that tab's
  place (`from_launcher`, `right.launcher`; whoever answers later hands it to `surface_made`). With
  Shift, or by the button of the row, the new tab goes to the other place first
  (`turn_launcher`). The surfaces of a new tab stand in two columns, in one where the rows have
  less than 428 points; the arrow keys go through all rows (`surfaces::neighbour`).
- `open_surface` is the user's. What an agent or the server opens goes through
  `add_surface`, `put_surface(.., user: false)` or `reveal_tab_of`, which never take the
  keyboard and never open what the user put away.
- A file opened from the tree is a preview: the next one takes its tab, and a double click
  keeps it. The Files tab gives a file its place.
- `corner_view.rs`: the window's top right corner has the buttons of the thread's details, its
  terminals (⌘J) and its side pane, and beside an open one the button that makes it fill the window.
  The window places them, not a pane, so they stay where they are; `room` is what the last strip of tabs
  leaves them. They act for the thread with the keyboard, else for the only conversation there is.
- Empty, the panel is a tab like any other (`Content::panel_launcher`, `Main::empty_panel_of`) that
  offers what can be opened there, each with its letter. What is chosen takes its place. A terminal
  in the panel is hidden and shown with it, not with ⌘J.
- ⌥⌘B hides and shows the panel, or opens it empty where nothing ever
  was (Settings, Layout, can say diff, files or browser instead); ⌘D and ⌘L do so for the diff and the linked items.
  What the user has hidden stays so when the thread is come back to (`PutAway::folded`).
- A terminal opens below its conversation, the next ones beside it. ⌘J puts them behind the
  conversation as tabs, and back below it. One of those tabs in front is put away
  by it too, and comes back there while nothing else was done (`companions::Front`). Only closing its tab asks, and ends the shell.
- The two buttons (and ⌘J, ⌥⌘B) keep to one rule, which `tests/it/corner_presses.rs` walks through in every
  order: a press changes what its button stands for and nothing else, the button is on exactly while that is
  drawn (not behind the pane that a narrow window shows alone, or that fills the window), and the second press
  gives back what was there. What is opened gets the keyboard. What goes away gives it back to where it was
  before (`companions::Turned`, forgotten once the keyboard is moved in another way), and leaves it alone where
  it was somewhere else. ⌘J never opens its terminal beside one of the side panel: it asks from the conversation.
  A pane that would fill the window but stood beside others is put away without that (`Main::turning`).
- What is opened from such a pane (a click in the list, a page's link) goes to the pane with
  a conversation (`other_talk`). Thread commands are those of its thread there (`talk_pane`);
  `terminal.*` and `chat.find` are the pane's own.
- Words that go into the message from beside it (a comment, "Add to chat") use
  `in_message_of(thread, ..)`: the conversation may be nowhere on the screen.
- `each_pane` and `of_panes` are the panes with a conversation; `every_pane` and
  `of_all_panes` are all of them. Whoever looks for a surface needs the second.
- What is said in a pane without a message field goes on to its thread's field, or over
  the window (`pass_notices_on`). A comment that is being written is kept by thread and
  file (`review::Place`).
- A new tab opened from a surface has that one's thread behind it (`bring_behind`), or the
  pane that shows it: without either it would have nothing to open things for.
- A list hangs on one exact key, never on a path: a button that two panes can both have
  needs a key with its pane (`diff_panel::place`). The face of a tab in the background has
  the key `other`, that of the shown one `tab` (tests: `beside::cross`).

Panes (`app/src/app/pane.rs`, `app/src/pane_view.rs`). `Main` holds the panes of the
shown workspace and derefs to the one that is worked for, so `main.draft` is that
pane's. `Pane` has what there is once for each thread on the screen; everything else
is `Main`'s, also what is kept by thread (`field`, `places`, `changes`, `terminal`,
`drafts`), because no thread is ever in two panes.

- Which panes there are follows from the layout (`sync_panes`); nothing else makes or
  closes one.
- Another pane is worked for only within `in_pane`, `with_pane` (to look) and
  `App::enter_pane`, all of which go back. What is for every pane goes through
  `each_pane`. Whoever changes something for a thread asks `pane_of(thread)` first.
- An answer runs in the pane that asked (`answer_in`). If that shows another thread by
  now, what is said goes over the window with the thread's name (`say_in`); if it is
  gone, the answer runs with an empty pane that is thrown away, and words that come back
  go to the thread's draft. So an answer may write `main.notice` as before.
- A stream is heard in its pane while that is there, else in the one with the keyboard:
  most streams are the server's and outlive the pane. The status of the folder, the
  setup, the shown page and the shown device are a pane's and end with it.
- `pane_view::own` walks over what a pane has drawn and gives every handler the pane's
  id, so a press acts there wherever the keyboard is, the screen reader's too. It does
  not reach three things, which say their pane themselves: a field's `on_edit`
  (`App::text_in`), rows built later (`virtual_rows`, `memo`: call `own` in the row
  function, as `thread.rs`, or `pane_view::later`) and callbacks of `Tx` such as
  `open_files` (`pane_view::act_in`). A new kind of handler of Rune needs a line in it.
- `Main::view` stays the server's. A pane reads its thread with `thread()`,
  `own_changes()` and `own_detail()`, never `view.thread`.
- Rows are keyed by `revision`, which counts from another number in each pane and server.
- Menus, dialogs and the details are drawn for the pane with the keyboard only,
  but for the lists of a Diff tab, which hang on their pane's own buttons. A question that
  waits for a second press ends when the keyboard leaves (`lose_keyboard`).
- What `tx` focuses or scrolls in a surface is named with its pane (`pane_view::focus`,
  `scroll_center_in`): two panes may have a find field each.
- Every pane has the same keys (`message`, `screen:term-1`), and `tx.focus(key)` takes the
  first in the window: the leftmost pane, whose agent or shell then gets the next words. Use
  `pane_view::focus` (waits until it is there) or `focus_now`; a menu gives the keyboard back
  with `.focus_return(pane_view::way_back(main, key))`, the key of a box round the field or the
  grid with the pane in it. `tests/it/focus.rs` refuses the forms without a pane; layers and
  pages of the window are in its list, each with the reason.
- The keys of the window (send, stash, close, the digits of a question) are for the front pane,
  the letters for whatever has the caret, and the two go together: a press in a pane takes the
  caret out of another (`pane_view::settle_caret`; Rune leaves it there when a link is pressed or
  the right button), and before a key the pane with the caret becomes the front one
  (`follow_caret`), except where the front one only shows more of that thread, such as its files
  (`shows_more_of`). `tx.blur()` in `on_any_press` is wrong: it is done after the press has given
  a field the focus. A test of a right click moves the pointer there first. While a menu is open
  nothing wakes for the caret: `comes_back` looks again when it returns. The same
  is done when another pane got the keyboard without a press while a dialog was over them
  (`note_front`, every `poll`): a caret that comes back from there does not take the keyboard
  along. A press or Tab ends the note.
  So what opens a page without a press in it gives it the caret (`tabs_view::focus`), as the
  shortcuts, a new tab's letters and the picks of "Go to file" and "Search in all files" do. A
  test that opens one by a call presses in it before it types.
  A link to a thread (`composer::follow`) gives the message field of that thread the caret, also
  where it is open in another pane, as the web app does when it opens a thread. Without it the
  caret stayed in the thread that was left, and Escape stopped its run (finding 603). Where that
  thread has no field to write in, `note_link` leaves the caret nowhere.
- With panes beside each other what has the focus and goes away leaves it nowhere
  (`pane_view::loses_focus`, asked in every run of `view`). Rune's rescue gives it to the next
  control of the window, which was a button of the pane beside, and `follow_caret` then gave
  that pane the keys (finding 224). What closes a menu or a dialog still gives the focus back
  (`focus_return`, `modal`); whatever else takes a control away and wants the keyboard to go on
  says `pane_view::focus` itself. A single pane keeps the rescue, except from the card of an
  approval or a question.
- A list hangs on the first of its key too: `.anchored("issue-actions", …)` in the right pane
  opened over the left one, or was cut away. Wrap the button in `pane_view::opens(main, key,
  button)` and hang the list on `pane_view::way_back(main, key)`; a `Menu` gets its name the
  same way. A list whose being open is kept for the whole server (`main.issues`,
  `main.devices`) is drawn only where `main.is_front()`. A page that moves into a pane needs
  this for its lists (`pulls_view`, `saved_views_view`, the submenus of `issues_view`).
- An edit of a queued message is kept with the drafts (`Unsent::editing`) through a
  quit and a new pairing, and comes back once the thread's queue is here: into the
  message while it waits, else into the field. So it is with a side chat's, once it
  is shown. It is still lost when its pane
  closes (the web app keeps it); the message itself stays in the queue. Each
  thread keeps its own edit.
- Words that come back while an edit has the field wait beside it,
  never in it (`put_back`, `append_to_draft`), in a side chat's field too.

## Arranging tabs and panes

`client/src/tabs/drop.rs` (what is under the pointer and what a drop does) and
`tabs/picked.rs` (several tabs at once) are the web app's `layoutDrag.ts` and
`paneTabSelection.ts`; `tests/upstream/tabs-drag.mjs` records its answers.
`app/src/app/carry.rs` is the state, `drag_view.rs` what is drawn and what hears the
pointer: thin wrappers around a tab, the strip and a pane. (`app/drag.rs` is another
thing: the order of the list. A row carries one payload, `ThreadDrag`, for all: over the
list it is placed there, over a message field it is added to the message, anywhere else
in the window it is carried to the panes, `drag_view::takes_rows`.)

- What can be dragged: a tab, or several chosen with ⌘ and ⇧; the "+" (a new tab);
  a thread of the list; the buttons of the pages at its foot. To: a place among tabs, a side of a pane, the left and right
  edge of all panes. A thread's menu has "Open to the side". Only threads of the
  shown server: the panes are one server's.
- A drag only looks until it is dropped, and the drop is one `rearrange`. A change of the
  layout under a drag ends it (`follow_drag`, from `arrange`): a pane's handlers do not
  run once the pane is gone, so the pointer's own "cancelled" can be lost.
- Where panes and tabs are drawn is written by Rune into `Live` values, by id
  (`drawn_rect_into`); `pane_frames` gives only those that are there now. A handler alone
  (`on_drawn_layout`) misses the last place: Rune stops telling after several frames in a
  row that the layout itself caused.
- `arrange` now calls the model's `arrange` after every change, which gives new columns
  their share. Nobody did before.
- The edges between panes show the layout as it would be (`drawn_layout`) and keep it on
  release. A column is not made narrower than 420 points by its own edge, a pane not
  lower than 240. Arrow keys on an edge go to ⅓, ½, ⅔.
- Keys: `layout.move…`, `pull…`, `cycleColumnWidth`, `focusFirst/LastColumn`.
- A drop runs in the pane the tab came from, so `rearrange` ends with `follow_front`
  (`app/pane.rs`) when another pane is in front: the keyboard goes where the tab went.
- Unlike the web app: Escape lets chosen tabs go also while the message field has the
  keyboard (it nearly always has it here), and Escape gives up a changed size.
- The tab of a thread let go over another pane's message field is added to that message, as is
  a row (`Main::field_under`); of several chosen tabs, each that shows a thread.
- A file, a diff, a terminal or another surface is a tab like any other here.
- Not built: what only the web's scrolling workspaces have (the bottom edge, the double
  click on an edge, hints), rows of another server.

## Earlier messages with Up and Down

`client/src/prompt_history.rs` (what comes back, and the steps) and
`app/src/app/recall.rs`: Up in the empty message field brings the thread's last
message back, further Up the ones before it, Down the other way. At the oldest one
that is here Up loads one page of older turns and goes on when it is there. Missing:
a side chat's field, and the blocks of context that old versions of the web app
wrote into a message's words: those come back as the conversation shows them.

## Escape in a field of the settings

It saves what was typed and goes a step back in the settings: `open_settings` and `close_settings`
send it (`Main::commit_typed`), since a field that is taken down with the keyboard in
it is never told that it was left. Fields of days take it back and stay. Unlike the web
app, so do how many skipped runs are kept (the rest is deleted) and what a server runs (a
provider's binary, launch arguments and ACP agent, a local command and its arguments).

## A side chat's field

`/side` and `/btw` (`client/src/side.rs`, `app/forks/side/command.rs`) start a side
chat with the rest of the message and its attachments. The side field takes files,
keeps its draft (`app/forks/side/keep.rs`), and has under it the composer's own
line of model, effort and access, with its lists (`Main::menu_of` says whose they
are). The branch stands there too, also with the details card open, and
switching it moves that chat's thread (`Main::branch_of`). The
output of an open, running command is followed (`app/forks/side/steps.rs`).

## A thread's linked pull requests

- `client/src/thread_pulls*`: the links as the shell says them, the web app's
  stacks and four orders, the one spelling of a key, what is read in what is
  typed to link one, and the two commands. Held against the web app's own code
  (`tests/upstream/thread-pulls.mjs`): 150 lists, 220 inputs.
- The server may name a project's repository only after the list; the shell now
  takes that answer in (`thread_pulls/identity.rs`), which a bare number needs.
- The "Linked items" tab (`thread_pulls_view.rs`): rows with stacks,
  copy, open, unlink or dismiss, and "Link pull request". The details card has
  the other links below the one it names.
- `client/src/pullwork.rs`, `app/src/app/pullwork.rs`: beside the card's row
  "Resolve", "Ready" or "Fix" as the web app chooses, and "Resolve conflicts"
  and "Ready for review" on the page. "Fix" and "Resolve" write the web app's
  words into the message field (nothing is sent), "Fix" with the chip of the
  pull request. A row's menu watches and stops watching. Held against the web
  app's code (`tests/upstream/pullwork.mjs`). The page has no "Fix": the web's
  there also carries the review threads.
- The dialog says title, author, base and state of what its link names once the
  typing has settled (only for the host of the thread's project). Rows say what
  a pull request's page has read since the row's last sync. The thread's linked
  issues stand above the pull requests (no hover card there).
- `client/src/publish.rs`, `app/src/app/publish.rs`, `publish_view.rs`: a
  repository without a remote offers "Publish repository" (the push button and
  the git menu's last row). Private is preselected, the place is said above the
  button, one request per folder is on its way at a time (closing the dialog
  does not forget it, worktrees and a new project's own publishing share it).
  A lost answer, and any refusal not known to come before creation, says the
  repository may have been made. While it runs the form's choices and fields are
  disabled. Nothing is created once the folder has a
  remote, from a detached head, or for an owner or name the server would read
  as another place (GitHub is sent with its host in front).
  Held against the web app's hosts and readiness (`tests/upstream/publish.mjs`).
  A host that is not ready is not chosen; its card says "Setup required", its
  reason is its tooltip, and a press opens the source control settings (an arrow
  only goes over it). What was typed is there again when the dialog opens next for
  that folder, but it is private again. When the server could not say what is
  ready, the press asks it again. Only tried with scripted answers.
- The list's order is kept on the device under the web app's key. It orders by
  what the rows say.

## Messages

`Main::notify` (`app/notices.rs`) puts a message over everything, settings
included; `notices_view.rs` draws it. A dialog puts the messages that stood there
before it aside, of every server, with their time stopped, and they come back when it
closes (`App::dialogs_are`). What comes while it is open (what came of it, an error) is
over it and can be pressed. The web app lays all of them over its dialogs; here they hid
the question in a narrow window. It counts the cards of `parts::dialog`, so a dialog still
made by hand does not do it. An error that is about a thread
(a send, a fork, a compaction) is `Main::say`: the line in the message field,
and a message over the window where nobody can see the field (settings, Usage,
a subagent, another thread). Never both on one screen. `notices/undo.rs` is the
web app's "Undo" at the foot of the sidebar (settle, snooze, unpin, archive,
discarded drafts; five seconds), and `thread.undo` presses it. A drop in the list that pins, unpins,
settles, un-settles or wakes goes the way of the row's menu (`Main::send_drop_step`), so it is
undone the same. A pin without a place of its own gets the key above the pins of every server
(`Main::key_above_pins`): one without a key lists below all that have one. Missing: the web
app's newest offer takes that key in a text field too, until another is pressed.

A finished "Commit & push" by key offers what the server's `toast.cta` says
(create or open the pull request). Clones are said over the window
(`notices/clones.rs`: "Cancel", "Open project", "Retry" and "Remove project")
unless the new thread of their project is on the screen.

The web app's other toasts with a button, and why each is not here:

- Missing: "Restore prompt" (no send to several models), "Replace draft" (linked
  prompts are not opened, row 69), "Attach to chat" and "Copy path" (the preview
  browser takes no screenshots or recordings), "Copy command" (no triage),
  "Voice settings" (no raw audio option), "Open app" (no "use in another app"),
  the app's own update (it has none).
- Missing too: the warning before sending an attached thread of another machine
  (such a mention goes without its record; no way to attach one was found).
- Not needed: "Copy message" (a refused message is put back into its field),
  "Open thread" after a retried first send (the thread keeps its id and "Open
  draft" is offered), "Copy" and "Save" in the browser (the desktop writes the
  clipboard and the file itself), "Open Sharing & access" for a permission (only
  pairings older than scopes).
- Out: what bears the other app's name ("Install" of its source control app, T3
  Connect, the GitHub star).

A thread made elsewhere has no toast in the web app either: it appears in the
list.

### What a screen reader hears

`notices/spoken.rs` tells a screen reader of turns that change and names the
window; the two rows of Chat, "Screen reader", decide how much
(`client/src/notices/detail.rs`, recorded from the web app's
`turnDetailAnnouncement.ts`):

- "Status only" (as at the start): "Working", "Needs approval", "Needs your
  input", "Done", "Failed", "Stopped". "Status and messages" adds each message of
  the agent once it has gone on to something else ("talia: …", cut after 2,000
  letters); the closing reply is never read. "Everything" adds the step it is on;
  a step waits while a message is still being read, and only the newest one is
  said.
- Every thread on the screen says its own, once; a change of pane replays
  nothing, nor does opening a thread or raising the level. The other threads are
  told by the list ("Done: title").
- "Screen reader window title": "Working: thread - project".

A step is said as its row says it (a command "Running cargo test", where the web
app names the program alone); a long message is cut after a letter, not after a
grapheme. No real screen reader has heard any of it: the tests read Rune's queue
of announcements.

A keybindings file the server cannot read is warned of once, with "Open
keybindings.json". Also said, as in the web app: a queued message cannot take
`/side` with it, a long paste became a file (and which key keeps it in the
words), a switch of the checkout that failed.

Over the message field, the chosen provider that cannot be used as it stands is
said with the way on (`client/src/sign_in.rs`, recorded from the web app's
`ProviderStatusBanner.tsx`): not installed or signed out ("Set up …"), a version
known to be broken or unsupported, no models, unavailable, limited ("Provider
setup" or "Open terminal", and "Refresh").

`tests/it/names.rs` goes over every scene: whatever can be pressed has a name, a
field a name or a placeholder, a list its rows (a line alone that says there is
nothing is no row), and a dialog holds the keyboard.
The hover card and what stands within one pane are no such dialogs: the window
beside them stays in use. A backdrop is hidden from a reader.

#### A try with VoiceOver (for a person with a Mac)

1. ⌘F5 turns VoiceOver on. In talia: Settings (⌘,), Chat, "Screen reader":
   announcements "Everything", window title on. Each row must be read with its
   name and its value.
2. Open a thread and send "read README.md, say what is in it, then run `ls`".
   Heard, in this order: "Working"; the step ("Read …"); what the agent writes
   before it goes on ("talia: …"); "Running ls"; "Done". Not heard: the last
   reply by itself, or any text a second time while it grows.
3. Send again and open another thread while it runs: nothing of the new thread's
   past is read; when the first ends, "Done: <its title>".
4. ⌘Tab away and back: the window is read as "<status>: <thread> - <project>".
5. F6 until a message over the window has the focus, Tab to its button, Escape:
   the message is read with its action's name, and the focus goes back where it
   was.

- A spinner that turns for ever keeps a headless window from coming to rest, so
  the loading message's icon stands still.

## The window

`app/window_frame.rs` keeps the window's place and the zoom in `window.json`
(rules in `client/src/window_frame.rs`) and asks about ⌘Q as chosen under
Settings, General, "Confirmations" (direct, hold, double press). The menus of
text and links are Rune's own, and a picture of a message or of the message
field has "Copy Image".
Missing: the Help menu (the web's only entry is "Check for Updates…", and this
app does not update itself).

- "Navigation entries" (General) keeps what is hidden under `hiddenNavigationEntries`, the web app's
  three names and `workflows`, which only talia has. Workflows count only while the server has them
  on: hidden and switched off, it is "3 of 3 on" without the arrow, and still hidden when they are on.
  "Restore device defaults" names it then too, and forgets it.
- The web app's words say that hold mode quits on two quick presses; its code
  and its test say that it does not (`QuitHold.ts`). Words and behaviour are
  both kept as there.

- The app quits when ⌘Q is let go after the hold; the web app hides its window
  at once and quits on the release.
- A picture is made ready for the clipboard when the pointer or the keys come to
  it, so that only one is kept twice in memory.
- A headless runtime keeps no `quitted()` after `tx.quit()`; a test reads
  `take_shell_request`.

- **A Mac's app outlives its window** (`app/closing.rs`, `DesktopLifecycle.ts`). Rune's `keep_running` only
  puts the window away: the panes, the words in every field and an open dialog are there when it comes back.
  So closing asks nothing and sends nothing that was typed. Rune answers the Dock icon;
  `App::come_forward` is for everything else (a notice, a link, the menu, a second start, `talia app`, a
  question before the app quits). `Tx::focus_window` and `rune_notify::bring_to_front` do not do for a
  closed window: the first ignores it, the second shows it without anything drawn in it.
  While it is closed the threads count as not looked at, so the system's notices come; microphones, reading
  aloud, players and recordings of the browser end; the diagnostics and the load of the machine are not
  asked for; an HTML page's worker goes after two minutes. The menu's View entries do nothing, ⌘Q quits
  without the hold, as upstream. An update that waits for the agents goes on waiting until the window is
  back (`Stands::Away`): the restart would open a window that the person has closed.
  In full screen the window leaves that first, because macOS keeps the empty black screen otherwise.
  `scripts/mac-close` tries it on GitHub's Mac. On Linux the app ends with its window as before.

## At rest

What the app costs while nobody touches it is decided in four places.

- **Signs that something runs** (`glance_view::pulsing`, `short_list/mark.rs`). Rune can step one
  alone, without a frame, only if it is a leaf that screen readers skip (`a11y_hidden`), takes no
  press and lies in no faded, blurred or turned layer; a rotation has to be on the icon itself.
  Anything else is a whole frame at each step. They rest while another app has the keyboard, and in
  rows that a list built beyond its edges (`sight.rs`). A sign
  that rests has another key: an element that only loses its movement goes on asking for frames.
- **Rune's spinner** is made by `Look::spinner`, ten steps a second instead of thirty. One in a
  part that is not memoised is a `Look::resting_spinner`, which stands still while another app has the
  keyboard.
- **What appears once** (the pill's list) moves with a `Tween`, not a `Sequence`: for Rune a sequence
  goes on for as long as its element is there, and every step of a sign is then a whole frame.
- **Times on the rows** (`app/label_times.rs`) change together: seconds at each whole second, all
  others at each tenth second, so an age is up to ten seconds late. Rows in a closed shelf ask for
  nothing, but a snooze still ends to the moment. A thread that works in a group is in sight under a
  closed shelf. A side chat or linked thread in a tab asks for its own seconds
  (`Main::counts_beside`): it has no row that would.
- **What the providers offer in each folder** is not in the configuration: with several accounts it
  is megabytes, sent whole at each change of a usage limit (47 blocks of 4.6 MB were counted in 20
  minutes). The app asks with `workspaceSnapshotsOnDemand` and gets one folder of one provider when a
  message field or a sent `$skill` needs it (`places::scan`). That answer leaves out what the
  provider has everywhere, so where it names no folder the configuration's list counts.
- **Messages of a server** (`Main::draws_as`, `client/src/shell/unseen.rs`). Of 227 messages of ten
  busy threads 221 changed only when the thread was written last, which nothing shows. The window is
  built anew only if something drawn differs. Both comparisons name every field, so a new one does
  not compile until somebody has thought of it.

- **The list of all threads** (`app/kept_list.rs`). With some 2,000 threads of several servers it was a
  third of what the app at rest cost and a fifth of what it cost in use: put together anew at every
  message, before anything of the window was drawn. It is now made of one value, `Source` (each
  server's threads, what is filtered, the preferences that order it, a drop that is held), and the
  code that makes it sees nothing else. The same source is the same list; rows that say more but
  stay where they are are changed in it (`ThreadRow::placed_as`, which names every field); only the
  rest makes it anew. A test build makes it again each time and compares, so what is forgotten in
  `Source` fails there. `App::lists_made` counts, for `tests/it/list_motion.rs`.
- **A message that draws nothing** does not say that the list may move either (`show_at_once`). It
  did, and that stayed so until the next picture: until then each turn of the app looked again.
- **When to look again** (`App::next_change_of`) is asked at every turn. The subagents of the open
  thread are asked last, and only if one of them is at work, and without making their rows
  (`Main::lineage_counts`): those shorten what each said.

`tests/it/at_rest.rs` steps every scene and fails where a sign needs whole frames.

Missing: a window behind an ordinary window of the same size still counts as visible for macOS
(seen on macOS 15: 8.6 frames a second), so what changes in it is still drawn. Behind a borderless
cover it draws nothing.

## Spell check

A field gets it with `.prose()` after its `build` (`prose.rs`), and only so: the message field and a side
chat's, comments and descriptions of pull requests and issues, comments on lines, quotes and what is marked
in a page, the commit message, a scheduled task's title and prompt, the instructions in the settings, a
workflow's reason, and the titles of threads, issues and pull requests. These are fields that the web app
leaves to the browser, which checks them. Not checked, as there: secrets, addresses, searches, theme JSON,
MCP servers, model names. An action's command is checked in the web app only because nobody switched it
off; here it is not. A few short names (a tab, a view, a group) are checked there and not here.

- The marks, the language and the suggestions are Rune's and the system's. On macOS it is the system's
  checker: it finds the language of each text itself, as in the browser, and "Learn Spelling" goes into the
  user's own dictionary (on Linux only until the app ends). On Linux it is the Hunspell dictionaries that are installed (`/usr/share/hunspell`
  and the like); without one there are no marks, and nothing has to be installed for the app to run.
- Code in backticks, fences, paths, addresses, names out of code and options stay unmarked. The browser
  marks those outside of chips; that was not copied. Chips are left alone by Rune.
- The word that is being typed gets its mark a second after the last key. While an input method composes,
  nothing is marked.
- A text over 10,000 bytes has no marks (`LONGEST`), where a browser would still have them. Rune gives the Mac's
  checker the whole text at each key; it answers beside the window's thread. Measured on GitHub's Mac, processor
  time of the app and the checker together for one key, with the check and without: behind 2 kB 45 and 11 ms,
  5 kB 65 and 11, 10 kB 122 and 13, 20 kB 185 and 13. From there an answer takes longer than the time
  between two keys. (A pasted text of about 32 kB becomes a file.)
- Without Rune's features `spellcheck` and `hunspell` all of this compiles and does nothing: that is how it
  was until December 24 (finding 467), with `spellcheck(true)` in five fields.

## The system's file dialogs

`dialogs.rs` is the only place that opens one: `open_one`, `open_several`, `save`. They hand on what was
chosen; cancelled they say nothing; a dialog that cannot be shown is told as "Unable to open the file
dialog" with the reason (on Linux: no desktop portal). Seven places use it: a message's files, a side
chat's, a page's file picker in the browser, a project's icon (one picture, in the project's folder), a
theme brought in (`.json`, several, from VS Code's extensions where they are) and written out, a picture
saved. What a file cannot be used for is said by the place that takes it.

- Until Dec 24 no dialog ever opened: Rune was compiled without its feature `native-file-dialog`, answers
  every request with an error then, and six of the seven places dropped the error. `dialogs.rs` names
  something that exists only with the feature, so the app does not compile without it.
- The feature brings Rune's `dbus` along: on Linux the app now follows the desktop's light and dark too.
- Unlike the web app, a single file that holds no theme says why at once, not first at "Add theme".
- A picture or a theme saved over a file replaces it, as the person answered: written beside it, then put in
  its place (`client/src/browse.rs::write_over`; a folder that takes no new file refuses it, in words). What is
  saved without a dialog never takes a file's place (`write_new`).
- A picture is saved also when its pane shows something else by the time the dialog is answered.
- `scripts/mac-dialogs` opens the dialogs of a packaged app on GitHub's Mac, chooses files with the
  keyboard and looks whether the app shows them. Tests: `tests/it/dialogs.rs`.
- Missing: choosing a project's folder with the system's dialog (`pickFolder`); ours browses the server's
  folders itself.

## Two servers on the window

`app/one_row.rs`, `app/beside.rs`, `client/src/tabs/one_row.rs`. The window has one row of tabs
and panes for the threads of all servers, as the web app's `layoutStore.ts` has. A thread of
another server opens as a tab among those that are there; the panes, what stands beside a
thread and the width of the list stay.

- What is open (`one_row::Row`: the layout, the closed tabs, the companions, who opened a tab
  that is of no thread) belongs to the window. Each `Main` works on a copy: `take_row` before a
  change, `give_row` after it (`arrange_with` does both). A `Main` has a pane (`pane.rs`) for each
  pane of the row whose shown tab is its own, else one blank one. So nothing may keep a pane's
  place for longer than a turn, and `layout()` holds tabs of other servers: ask `is_mine`.
- `App::settle_tabs` (every `poll`, and after each act on a server) follows the row: the servers of
  the shown tabs are on the window, and that of the tab with the keyboard is `App::main()`. Never
  move servers by hand: change the tabs. It waits for a server that has not said yet what it has
  (`tabs.kept`, `tabs.wants`).
- What a person asks for on another server goes through `App::there(server, act)` or
  `App::show_there`; what a server changes by itself never moves the keyboard (`keeps_keyboard`).
- A tab of another server than its pane's can be closed only by its own: the pane's asks
  `Ask::Close`. A tab whose server is gone or not connected is just dropped (`drop_tabs`).
- Issues, pull requests, workflows and usage have one tab each on the window. Opened on another
  server the tab becomes that one's (`claim_page`); the web app's pages show all servers at once.
- Kept in `tabs.json` as one entry for all; the older one per server and `window-servers.json` are
  read once and joined (`client/src/tabs/kept.rs`).

- Every server keeps its own `Main`, with its connection, tabs, fields and files. One is
  `App::screen`, the one with the keyboard; the others are parked with `aside == false`.
  `aside == true` is a server that is not on the window. `beside.behind` says that another
  server has the keyboard.
- What a handler of a pane does is done on the pane's server: `pane_view::own` gives every
  handler its pane, and `App::enter_pane` lends that pane's server the place of
  `App::main()` until the handler is done. A press in a pane, or the keyboard coming into
  it, gives its server the keyboard for good (`pressed_in`, `keyboard_in`, `front_server`).
  Pane ids are unique in the process, so a pane says its server. **An answer that is heard
  later must carry the pane or the server**, never ask `app.main()` who asked:
  `pane_view::Asked` for what belongs to a pane's thread, else `shown_server()` when it is asked
  and `server_mut(..)` when it is heard. A number in an element's key is counted over all servers
  (`watch_number`).
- A field hands out its text, so it cannot be lent anything. It must find the text by its
  pane: `app.text_in(pane, ..)` for what a pane has, `app.field_of(pane, ..)` for what a
  server has once, `app.diff_of(pane, ..)`. A field that asks `app.screen` instead takes
  nothing while its server has not got the keyboard (`pane_view::edited_in`); it does not
  write into the other server.
- What is drawn: `drawn_in(server, ..)` makes `App::main()` and `shown_server()` those of
  the server that is drawn; `drawn_pane(pane, ..)` for a row that is drawn later. The
  closures of `virtual_rows` (key, row, height) are such, and `own` does not reach them.
  `App::front_main()` is the one with the keyboard also then. `composer::focus`,
  `tabs_view::focus` and `pane_view::focus` do nothing for a server behind: it must not take
  the keyboard by itself.
- Settings and dialogs about another server do not bring it to the window: a project's page and "Link a
  machine" open the settings about that server (`open_settings_of`); the editor and the deliveries of a
  task (`task_dialog_there`, `settings_page::task_dialogs`), "Continue on another machine…" and "Add to
  another machine" (`handoff_view::dialog`) stay on the screen of their server and are drawn from there with
  `drawn_in` and `own_machine`. Only opening a thread goes to its server (`open_there`).
- The width of the list is one for the window (`tidy::Window`).
- Menus, dialogs, pages, the palette and the list are those of the server with the keyboard.
  A server that loses it closes what was only up (`leave_front`): a new menu or a new card under
  the pointer goes into `put_away_what_hangs`, or it is there again when the keyboard comes back. Its messages (toasts)
  stand left of the others', and their buttons run on it (`notices_view::all`).
  A commit dialog, the question before a push and the list of repositories stay: they are not
  drawn while another server has the keyboard, and are there again with what was written when
  theirs has it (`git_actions::layers` draws those of the front server only).
- The drafts at the head of the list are those of every server, the latest begun first
  (`App::every_draft`; a new thread's `begun` is a time of day for that). A row's press, menu and
  "Discard draft" are done on its server, as those of a thread's row are.
- The caret and the keyboard go together over all servers: after a press `settle_caret`
  takes the caret out of the pane of another server, and `follow_caret` gives the server of the
  pane with the caret the keyboard before a key.
- `poll` hears and ticks every server on the window (`each_on_window`), at least once a second.
  What is done in `poll` for `app.main()` alone happens for the server with the keyboard only: a
  new tick goes into `Main::tick_first` or `Main::tick`, with its next time in `Wakes`.
- The details card is one for the window: that of the server with the keyboard. It stands beside only
  while the whole window has one column (`card_inline`, set for every server in `lib.rs` `view`); else it
  floats, and `leave_front` closes it. The last server's upper right pane keeps room for the buttons of the
  corner (`corner_room`).
- What fills the window is one for all servers (`one_row::set_fills`), and the others are told of it at once
  (`App::settle_tabs` after a key or a press): a conversation of another server goes out of sight and comes
  back where it was read.
- `Main` cannot change the window; it asks (`ask_window`), and `App::window_asks` does it
  when no pane is worked for.
- A server that is away has its panes from the local copy, with the banner over the field; one
  whose token cannot be read has a stand-in with "Try again" and "Close" (`beside_view::closed`).
- Dragging: a row or a tab of any server goes into any pane, strip or edge, and a row into a message
  field of any server (`drop_on_message`, which runs in the field's pane). Where panes, strips and tabs
  are drawn is known to the row (`one_row::Drawn`). The handlers of what is carried are not wrapped by
  `pane_view::own`; they name the pane.
- Removing a server closes its tabs (`App::forget`, `window_forgets`).
- A list on a page hangs on `pane_view::way_back(..)`, and `leave_front` closes it, together with a
  merge that waits for its second press.
- For a pane in a window of its own: lending needs only the pane's id (`enter_pane`, `drawn_pane`,
  `field_of`), whichever window draws it. What hangs on one window: the server with the keyboard is
  one for the whole app (`App::screen`, `keyboard_in`), so a window that gets the keyboard must call
  `keyboard_in(pane, tx)`; menus, dialogs and questions are drawn by `lib.rs view` for that server
  only, in the first window; and `beside.behind` stops `focus` for a server that is behind.
- Other than in the web app: a page shows one server, and a card under the pointer over a link shows
  only for the server with the keyboard.

## Without a server

`client/src/offline.rs` and `offline/` (the copy and why there is no connection),
`client/src/client/kept.rs`, `app/src/app/offline.rs`, `offline_view.rs`.

- The list and the opened threads are kept under
  `<the app's folder>/servers/<server>/copy-<sign-in>/`, as the server sent
  them, 0600 in 0700 folders, at most 200 threads of 4 MiB each. It goes with
  the server's removal; a copy of a revoked sign-in stays until then, as in the
  web app.
- The list goes on from its copy: the server is asked for what changed after its last number (`afterSequence`). With
  3,300 threads and a database that is not in memory it takes the server 2.4 s to read the whole list, and 0.04 to 0.4 s
  to say what changed. It sends the whole list by itself where too much did (`talia-shell`, `missed.rs`). The copy is only
  shown, and all is asked for, if the server is another release than the one that sent the whole list or does not say
  which it is, if its database has had another migration since, if the app asks for the list in another way than then
  (`list_subscription`), or if the last whole list is over twelve hours old, as in the web app: a row can change without
  an event, and what is wrong would stay. What is added to the copy makes that time no newer. After a row that this
  version cannot read, or an item of a kind it does not know, the next start asks for all too, since the numbers go past
  it. `ShellView::copied` stays
  until the server has said all that changed. If the server's list or a thread cannot be read, what came from the copy is
  emptied.
- An opened thread goes on from its copy: that is read first, and the server is asked for what came after its last number
  (`afterSequence`), as the web app does. The server sends all of it by itself where it cannot go on from there or too
  much is new (128 events, 1 MiB). The file has the snapshot and every later item, in its order, also those this
  version passes over (a later one may read them, and the server does not send them again);
  only that is left out which a later update of the same row replaces, as the server does.
- In doubt the copy is only shown, and all of the thread is asked for: the server is another release than the one that
  sent the snapshot or does not say which it is (a talia that somebody built), the app asks for threads in another way than then (`opened::subscription`),
  the file is from before the app went on from copies, an item of it is not new, a question waits whose row is not there,
  a subagent is at work (it can end without an event that would be sent again), or
  more than 4 MiB came. `Record` then keeps the newest about each thing.
- A server whose data was put back from a backup gives the same numbers again, for other events. So each number is kept
  with the name of the run of the server that gave it (`eventLogId`, `ShellFold::log`, `ThreadFold::log`), in memory and in
  the copies, and sent beside `afterSequence`; the server sends all where its log does not have that place (`talia-log`).
  A list says the name with each whole list, `synchronized` says it where the app sent another or none. Until that word the
  old name stays beside new numbers, which costs one whole answer at most. Not noticed with a server that says no name.
- What will probably be opened next on another machine gets its copy brought up to date before it is pressed (`app/src/app/likely_next.rs`):
  those that ask, those that are over, the pinned and the newest, five of each machine, or eight if so many ask or are over. It is the loading ahead of a row under the
  pointer (`load_ahead.rs`), once, one thread at a time, and it is let go when all of it is there, which writes the copy. No stream stays. The web app
  warms no rows, because each would keep one (`Sidebar.logic.ts`). It waits until two seconds after the last input, and does nothing for this computer's own server or over a
  metered line. For a window that is not seen or closed only those come that ask or are over, so that an answer that a notification told of
  is there without a connection too (`idleThreadPages.ts`, which has no such limits). On Linux only a mobile network is known to be metered, not a phone's hotspot. It has no clock: it looks when a list has news.
  - It ends without a mark against the machine when somebody presses a key or a button, sends a message or opens a thread, when the window is hidden and the thread neither asks nor is over, and when the connection is lost.
    One that was refused, was too large or took over four seconds is asked for again only when its row has news. After one that was slow the machine is left alone for ten minutes. For a window that is not seen the slow one then comes again after the others, since one that is over rarely has news.
    A window that goes out of sight or is closed lets go of what the pointer loaded ahead: Rune does not say that the pointer left the row, and a held row keeps everything else back.
  - The limits: 40 threads and 10 MB in an hour of each machine, and 1 MB a thread, over Talia Connect too. The client counts the bytes as they were on the line, packed (`View::brought`), and with them what the
    pointer loaded ahead. A server sends a thread in one go, so what is left of one that was too large still arrives. It is counted, and nothing more is asked for until there is room for a whole thread again.
    They are only in memory: an app that starts again counts from nothing.
- Why there is no connection is a `failure::Failure`: the sentence, and the part of the way and the
  cause as far as somebody said them. `offline/diagnosis.rs` makes the web app's headline of it
  (`tests/upstream/diagnosis.mjs`). Three things are other than there, on purpose:
  - A cause such as `dns` or `tls` comes from Talia Connect alone. What this device meets itself at the
    tunnel's address is "This device can't reach …'s tunnel".
  - An answer over the tunnel that is not talia's own (a 502, a 530) names no part of the way: it may
    be the tunnel's outer end. The web app takes it for the machine.
  - Where Talia Connect answers no without a known cause, it "returned an error". The web app says that
    it cannot be reached.
- The closed notice has a few words of the reason also while it is tried again (`diagnosis::meanwhile`). They name
  the kind of failure and not its details, so they stay the same from one attempt to the next. The hover card of a
  row has them too.
- This computer's own network can be why (`app/internet.rs`, `client/src/internet.rs`). No request is made to find
  out; `transport::open_to_cut` notes what came of each connection that the app makes anyway:
  - **No network:** the system says so, and this computer has no number in any (`transport::leads_out`). The system goes
    by the way to the internet: with a number, or with a machine at home connected, it counts as "no internet". Numbers
    of bridges without a card beneath (Docker, libvirt) and Tailscale's do not count; those of another VPN do.
  - **No internet:** Talia Connect and the list of releases both did not answer within eleven minutes, and nothing on the
    internet answered since. It says "seems". A person's own machines never show it, however many are silent: they may
    be off. So it is seldom said: only with a sign-in at Talia's own Talia Connect and where releases are looked for.
    The list is asked every ten minutes, so the words stay through a long outage.
  - An answer counts from anywhere, also a refusal or a certificate that is not taken. A silence counts only where
    the caller names itself as a `Witness` (`Trust::asking`): pictures and icons in a thread do not.
  - The first answer ends it, and so do another network, a sleep and the time. Only an answer has machines tried, at
    most once in a minute, also when the words ran out before it: those that the internet was blamed for and those over
    SSH, and none that was given up.
  - A machine that is connected over more than the home network proves that there is internet, but not in the first
    16 seconds after the network went. SSH is no proof and is not blamed on the internet: nobody knows where it leads.
  - It takes the place of a failure that is a silence (`Failure::of_the_network`), never of an answer. This computer's
    own server is left out, and as far as "no internet" goes a machine with neither a public address nor Talia Connect.
  - It is said once for all machines: in the sidebar's line, or on the page of environments over the map
    or the list, where the line of the sidebar is not shown. A row has its headline alone.
- The code that a device shows while it waits for approval is a field of its own (`Failure::code`). It is
  in no `Debug`, and in nothing that is copied.
- "Details" (`offline/details.rs`, `connection_details_view.rs`) stands in the notice and in the
  machine's row, and is open in both or in neither. Other than the web app's:
  - Where nobody named the part that failed, the likely one says "Probably failed" with a "?". The × is
    for what was seen to fail. A machine that waits for approval has neither.
  - Under the headline stands the first of "What to try", not the raw sentence: that is in the details.
    Only a connection that was given up shows the failure's own words, if they name no part of the way.
    A step that begins with the headline's sentence goes on after it, and the short reason stands in the
    closed notice alone (`Said::brief`).
  - What is copied leaves out words that another program wrote (`Failure::foreign`), and goes over the
    rest word by word: it hides rather too much. It has no steps, as they may hold the code.
  - "More info" leads to a heading of `docs/connect-troubleshooting.md` on GitHub (`connect/guide.rs`),
    for a way over Talia Connect only. It has three headings for upstream's one about sign-in, account
    and link. Whoever renames a heading changes its link too: a test compares them, and versions that are
    out keep the old one.
- A machine that waits for approval says so in the list of threads and on the map (`Main::link`), where the
  web app says "Reconnecting".
- Written as seldom as the web app writes (list 10 s, open thread 2 min and at
  leaving it), and also at the end of a turn and when the app closes, which
  waits half a second for it.
- While not connected a running turn has no clock and no Stop. The banner over
  the message field says why and when it tries again; it took the place of the
  sidebar's connection line.
- A thread that was opened from the copied list and not touched gives way to
  the first one of the server's list.
- The tabs of the last time are shown with the copied list as they are. Those of
  threads that are gone are closed by the server's list only.
- `config.json` beside the list has the few things of the server's configuration
  that the first page is drawn with (`offline/config.rs`: accounts with their
  models, options and last limits, kind of machine, thread groups on or off), so
  that nothing changes when the server speaks. It has no address, plan or token
  of an account. The web app keeps the whole configuration. Draw with
  `Main::drawn_config`, `drawn_accounts` and `drawn_catalog`; whoever asks what
  the server can do or allows, or what a message is sent with, takes
  `server_config` and `catalog`, which are empty until the server has said it.
  Until then the effort cannot be changed, and the card's limits are grey with
  the time they were read, of another day only the day. The limits of an account that goes through a hub or
  has quotas of another source are not kept: more is shown of them than what the
  account says of itself. Of an account without limits only the kind of reason is kept, so that the row
  "Limits: Unavailable" does not push the card down later; the provider's words may have an address in them.
- What this device keeps of an SSH server goes by the address in the saved list
  (`pull_sharing::address`), never by `Main::origin`: that is a door on this
  computer with another port at each start.
- A client that finds nothing waits longer each time, up to five minutes. Whoever
  makes a server reachable (an SSH connection that is up, the server on this
  computer) calls `App::connect_now`, also for one that is not shown.
- The first start of a program that is new on a Mac takes seconds, because
  macOS looks through it: 3.4 s for `talia` (244 MB), 14 ms from then on. After
  an update the server may not run until the new version has shown that it does
  (2 s), so meanwhile the program is only asked for its version (`Local::warm`).


## Open files

`client/src/file_tools.rs` (and `file_tools/markdown.rs`), `app/src/app/file_tools.rs`,
`app/src/file_tools_view.rs`. The web app's `components/files/`.

- A PNG, JPEG, GIF, WebP or SVG is a picture, through `assets.createUrl`
  (`media-file`): its size, fitted, zoomed by buttons or pinch.
- A file that is no text and has no view here says "No preview for this file" with "Download", and with "Open" and
  "Reveal in …" where the host has a file manager (`no_preview_view.rs`, scene `file-binary`). "Save file" and
  "Download" of any file write it as it comes, so its size does not matter.
- A Markdown file has Preview and Source; the choice is kept on the device.
  Preview leaves front matter out, and links and pictures start from the file's
  own folder (`tests/upstream/file_markdown.mjs`).
- A box of a task in Preview is pressed (Rune's `on_task_tx`, the box's byte in
  the source): the editor's text is rewritten (`Main::tick_task`) and saved as
  typing is, with the same question when the disk changed. A file that is only
  read has boxes that cannot be pressed. A `[~]` item is a box here and checks
  to `[x]`; the web app shows it as text. The page of an editable file is drawn
  from the editor's text.
- A CSV or TSV file is a table or its source ("Table" / "Source", kept, table
  first): `client/src/file_tools/table.rs` (the parser, the choice between `,`
  and `;`, numbers and dates, recorded from upstream by
  `tests/upstream/file_tables.mjs`), `app/src/file_tools_view/table.rs`. Head
  and row numbers stay while it scrolls, rows are virtual, and a table of more
  than 30 columns draws those in sight. No sorting (the web app has none).
  Unlike the web app: a file over 1 MiB shows only its beginning (the web app
  reads all of it), column widths are estimated from the count of letters, and
  there is no "select all, copy" of the whole table (the header's copy button
  does that).
- Missing in Preview: `#heading` links, pictures from the web and `data:`
  addresses, HTML such as `<img>`.
- A text file of the project is edited where it is shown (`app/file_tools/
  edit.rs`, `client/src/file_tools/{save,text}.rs`): written 500 ms after the
  last letter, at once on ⌘S or when the tab is left, as the web app's save
  sessions (`tests/upstream/file_saves.mjs`). Files that are cut off (over
  1 MiB), not text, or outside the project are only shown. Line breaks, a
  missing last one and a byte order mark stay.
- Unlike the web app, autosave asks when the file changed on disk meanwhile
  ("Keep mine" / "Take the file's"): the file is read before each write and an
  agent's change is never overwritten silently. Under the question both texts
  stand where they differ (`client/src/file_tools/diff.rs`: 2 lines around
  each change, 200 rows at most). The write also names what was read
  (`expected`, talia's own field of `projects.writeFile`), so talia's server
  refuses a change made between the two, and it is compared and asked. Known
  gap: an older or upstream server ignores the field, and there a change within
  that one round trip is not seen.
- Unsaved text stays in memory through a closed tab, another thread, a lost
  connection, another server and pairing again (`app/file_tools/edit.rs`,
  `take_over_files`). A server that is put aside is still written to
  (`files_tick_all`). A write the server did not answer is sent again after 5 s
  and said.
- A quit, or closing the window, with something unsaved is put off for up to
  4 s while it is written; what is then left is named, with "Stay" and "… and
  lose the changes" (`app/file_tools/quit.rs`: `files_allow`, Rune's
  `on_quit_request` and `on_close_request`). The question about workflow drafts
  comes first. Unsaved text is not kept on the device: a crash or a forced quit
  loses it. Removing a server says which of its files are lost.
- Tab types a tab in a file that has lines indented with one, else four spaces.
- An open file is read again when its tab is shown, not while it stays open.
- Not built yet: PDF (the decoder's name, licence and size go to the lead
  before it is added).
- An HTML file has Preview and Source (kept on the device, Preview first). On a Mac the system's web
  engine runs it (`web_engine.rs`, below); elsewhere the app draws it itself,
  as it does the pages agents show (`native-html.md`; `app/file_tools/page.rs`,
  `file_tools_view/page.rs`); until December 25, 2026 a hidden tab of the server's browser did. The
  text and what lies beside it (style sheets, scripts, pictures, fonts) come over the asset URL the
  web app puts in its `<iframe>`: the worker says which files the page asked for (`Said::Wants`), the
  app gets them, and the page is opened anew with them, up to 6 times, 300 files and 32 MB. What is
  typed is written first. The page is drawn again, over the old picture, when the file is read with
  another text; when, after a change in the workspace, the server gives the page another
  `fileRevision` (the page and the files it loaded, as in the web app); and on the refresh key. It
  is closed as soon as it is not on the screen. A link to a file beside it opens that file.
- Not there in a page the app draws itself: anything from the internet (a script or a font of a CDN; the page says
  what it lacks), a file that a script asks for only after the page is
  there, zoom, and links to a place within the page (`#parts`), which do nothing.
- Not carried over from the web viewer: "Open in preview browser", keeping the
  scroll position when the page is drawn again, and following the app's light or
  dark.

### An HTML file in the system's web engine

- `web_engine.rs` has the engine as a trait. Only the running app has one (`notify`), so tests and
  pictures draw the file themselves. On a Mac it is a `WKWebView` through the crate `wry`, in a
  `NativeView` of Rune's, which puts it at its place, clips it, hides it behind a dialog and cuts out
  what lies over it. Linux: the next section.
- On a Mac the view is made at the first look after the slot is in a window: `wry` ends the program without one.
- The page comes from this machine: `media_relay.rs` gives it an address with 128 random bits, and what
  is asked below that address is asked of the server in the page's folder (`file_tools::beside`).
  Nothing else of the server can be named, and no session goes with it. The server's `sandbox` policy
  is left out there: it takes the origin away, and with it modules, `fetch` of the page's own data
  and storage. It protects the web app the page is a frame of; here there is none.
- The internet is there as in a browser, over https and http (decided by the user on December 25, 2026), so a page can
  send out what it reads in its folder, and its script can lead the preview to a website and take along what it holds. It can
  also send requests to programs on this computer (`localhost`), whose answers it cannot read unless they allow that. The
  same holds in T3 Code: its frame for such a file and the policy its server sends set no limit for the network. The page
  gets no camera, microphone or place, downloads nothing, opens no window, and what it stores is gone with it.
- A link out of the folder goes to the person's browser: a script before the page's own gives it
  `target=_blank`, and the engine then asks for a window, which it does only after a press: `vendor/wry`
  says so to it, since on a Mac pages may otherwise open windows as they like. A script
  that sets `location` stays in the preview.
- After a change the page is loaded anew where it was scrolled to. The server signs a new path every
  time, so the app names the address the engine has (`Source::Shown`), and the relay puts the new path
  behind it. The signature holds for an hour, and an unchanged page gets no new one: after that a file
  it has not asked for yet is refused, until something changes or "Refresh" is pressed. A page that
  went to another site is back at its address.
- `mac-run` shows `native/looks/media/page` on GitHub's Mac; the page lists what works.

### The web engine on Linux

- It is WebKitGTK 4.1 of the system's, in a program of C (`native/web-linux/main.c`, 28 KB) that the app
  carries in itself (`TALIA_WEB_ENGINE` at the build, `linux-app.yml`) and starts from memory: the
  updater replaces the app as one file. A build without it, a system without the library and one that
  starts nothing from memory draw such files themselves, and the log says so.
- WebKitGTK cannot be put into another program's Wayland window, and GTK 3 is not wanted in the app. So
  the app is the program's display: `crates/display` speaks as much Wayland as GTK 3 asks for, over a
  socket pair, on X11 and Wayland alike. It gets the window and its menus as pictures in shared memory
  (read, not mapped) and shows them as the browser tab's.
- Up to 2.50 (Ubuntu 22.04) the process that runs the page ends when it finds no display, though it
  shows nothing on one. It gets one apart, by a name in `XDG_RUNTIME_DIR` (`talia-web-<n>`), from which
  nothing reaches the window. 2.52 never asks. That display keeps nothing it is sent, but `wayland-backend`
  keeps files that come with requests that take none, until the sender leaves: a page that has broken out
  of WebKit could use up the app's files that way. Accepted: the way out is a process for that display.
- GTK takes whole pixels to a point: at 1.5 it draws at 2, and the picture is made smaller.
- A key goes by its place on a US keyboard, whatever the person's is; a sign that has none there gets a
  key made for it in a new map (`keys.rs`). Rune repeats a held key, the program does not.
- WebKitGTK scrolls four pixels for one of the wheel's; `seat.rs` takes that back.
- The program has the clipboard only with a paste or a right press; what is copied in it is asked for
  at once. Choosing a file or a colour, printing and dragging out are left out, since each opens a window.
- WebKit's own sandbox is always on, but for an MCP app where there is none: see "No website without a sandbox".
- Without a graphics card for it, about 40 pictures a second at 800 by 600.
- `native/web-linux/try <program>` does with a page what a person does, and needs no screen.

### What a page of the project can reach

This is of a page the app draws itself.


It runs scripts on this computer, in the process that draws pages, which has no network, no files
and no session (`native-html.md`). `tests/it/file_page.rs` shows it with the real server.

- Gets: the files of its own folder and below (the whole project for a page at the root), by the
  server's rules for the asset URL: none that is hidden, none above, nothing a link leads to
  outside. The app asks only for addresses under that URL (`file_tools::beside`), whatever the
  worker says.
- Cannot: send what it reads anywhere. A link that the person presses is opened as one in a chat.

- In a headless test a typed letter is in the field only after the next frame
  (`settle`). `tests/it/file_tools.rs` has the editing on a real server.

## Opening from outside (row 69)

- One app runs: who holds `running.lock` in the app's folder takes requests from
  `running.sock` beside it (0700 folder, 0600 socket, one line of JSON each way, 64 KiB
  and 5 s at most). The lock, not an unanswered socket, decides whether a socket was left
  behind, and it is kept where no socket can be. `client/src/outside/socket.rs`.
- `ok` means the window's thread took the request. After 10 s without, the second start
  fails with words and the request is dropped. Beside an app that quits, it starts.
- `talia-native <folders | files.html | links>`: the folder's project (added if new, never
  made on disk), the page in the thread's browser (else a new thread without a project,
  with the page beside it), or the thread. Links: the web app's forms only
  (`client/tests/upstream/thread-links.mjs`); a paired server's link named here switches
  to it. Any other link is read as one from the system.
  Anything that begins with `scheme:` is a link; a file so named is written `./a:b`.
- Options: only those for pictures and scripts, which run alone; any other is refused.
  Eight targets wait at most, one opened after the other, and no time counts while there
  is no server, except for `talia app`, whose command is waiting.
- A folder or a page goes only to a server whose data is on this machine: beside the
  keybindings its configuration names lies its `environment-id` (`data_is_here`). If the
  one shown is not, a paired server at a loopback or own address is switched to. One
  paired by a name of this machine is not found that way while another is shown.
- A link from the system has its own way in (`--link <link>`, `App::open_link`; on a Mac
  Rune's `on_open_url`) and never reaches the code that reads paths. It is read by
  `client/src/outside/link.rs` (`client/tests/upstream/outside-links.mjs`): `talia://pair`,
  `talia://new`, `talia://threads/…`, the web app's forms, and web addresses.
- Such a link shows a thread or starts a new one unasked (an empty new thread, else another
  one, as "New thread" does, so a new thread's words stay). It asks before it switches to
  another server, loads a web address, makes the folder for threads without a project,
  writes over a draft (the question names the thread; "Replace draft" takes its pictures
  and files too), or takes typed words away. It sends nothing. One question stands at a time.
- That last question is one rule for a folder, a second window, a link and a notification
  (`Main::being_written`, `app/outside.rs`): Settings forms, the project action, the commit
  dialog, "Add a secret", a card's environment dialog and secret request, a page's sign-in
  and prompt. A new field that leaving would empty belongs there. With a terminal pane in
  front the thread is opened in its conversation's pane, so the cards of that one count.
- A link's prompt never answers an agent's question, which has a field of its own.
- Beyond upstream, which gives the field the keyboard when a thread opens: after a link no
  field has it, plain keys typed at that moment are swallowed, Return neither sends nor
  approves until the message was clicked or changed, a dictation does not send them
  either, a line under the field says the text came from a link, the words are not kept
  for the next start until touched, and the buttons of a question about a link take no
  press in its first half second.
- A pairing link fills the pairing screen, says where it leads (also after the field is
  changed) and takes no press on Connect for half a second, counted from the filling, not
  from when the screen is drawn. It does not write over a link typed there. One that
  starts the app waits for the screen of that start.
- A pull request's web address, given by the system or the command line, opens the app's
  pull request page (`app/src/app/outside/web.rs`, upstream's
  `DesktopWebLinkCoordinator.tsx`) where `pullRequestLinksOpenInApp` is set and a project
  has the repository; else it is a web page like any other. It only shows: a server or a
  request that cannot be read says so on that page.
- A pull request by `talia://new?pr=` (`owner/name#N` or a forge's address;
  `app/src/app/outside/pull.rs`, upstream's `NewThreadLinkView.tsx`) opens the latest
  listed thread that shows it, else one the projects' server knows
  (`pullRequests.linkedThreads`), with the prompt. Else it asks "Check out" (a new
  worktree, where the server runs the project's setup script: nothing before that press),
  or offers the clone. Only the server shown is looked at; upstream searches every one it
  knows.
- A new thread waits for one checkout, the last one asked for it (upstream's
  `trackPendingDraftCheckout`): a send waits with it and does not go if the words change,
  the checkout fails or its message is put away; a thread that goes to another project or
  machine gets nothing, and says that the message was not sent. The link's task comes after
  what was written meanwhile. It applies to the checkout dialog's answer too.
- A question with a long name, address or folder says its start and its end. With several
  paired servers it names the machine.
- A repository that no project has, of `repo=` or `pr=`: "Clone {name}" or "Use without
  project", both on a press; the question names the address and the folder, which is the
  server's for new projects and never the link's. Only a host whose kind the app knows is
  cloned from (`forge_of_host`), over https. After a `pr=` clone the link is opened again,
  as upstream. An archived project does not count, as upstream; a folder opened from
  outside does bring one back.
- Stricter than upstream: an address with a user, a password or a token in it is not read.
- Registration: `scripts/mac-app` (`talia`, `http`, `https`, `.html`);
  `scripts/release/talia-desktop.desktop` (`.html`) and `talia-desktop-url.desktop` (`talia`).
  Folders are no document type: upstream registers web pages and links only
  (`scripts/build-desktop-artifact.ts`), and where a Linux desktop has no default for
  folders, a program that claims them can become it.
- `talia app [folder]` (`client/src/outside/control.rs`, `control/unix.rs`, upstream's
  `DesktopAppActivation.ts`): the app that runs listens at `<tmp>/talia-<uid>/<hash>.sock`,
  hashed from `~/.talia/userdata`, one line each way, upstream's codes and sentences
  (`client/tests/upstream/app-control.mjs`), 15 s. The folder goes through the function a
  second start's folder goes through, and the answer names the project and the new thread.
  It answers `platform-mismatch`, and `environment-unavailable` after 12 s without a server
  of this computer, on the pairing screen too. A request the command stopped waiting for is
  not begun.
- On Linux a read of a socket that has a time limit can end with `Interrupted` when one of the app's processes ends,
  and the system does not begin it again by itself. That is so without a handler for `SIGCHLD` too (seen, about one
  run of the tests in twelve beside many processes). It goes on reading then. A Mac begins it again by itself (by
  Apple's source, not tried). And a process that is being started holds a copy of every open file and socket until it
  has begun: unlock a lock by hand, closing it is not enough.
- That socket gives access and asks nobody: whoever can connect adds a project for any
  folder. Only this user can: the folder is this user's, 0700 and no link, or the app does
  not listen (another user who takes the name first only stops the command). What lies at
  the address at start is replaced, a link as itself; later only an empty place is taken
  again (looked at every second), and on quit only the own inode is removed. Another app
  that starts takes the address over, as upstream's does. A caller has 5 s and 64 KiB,
  eight are heard at once.
- The command is not built here yet, so the two have not been tried against each other.
  The real program was seen to bind the socket; answering it in a real window was not tried
  (the build machine has no `libxkbcommon-x11`).
- Missing: Linux as the web browser; a Mac link that starts a program which is not the
  bundle. Not tried on a real desktop, and no clone or checkout of a link was run against a
  real host.

## Settings, and names in the tree

- Row 25 so far (`app/src/app/settings.rs`, `settings_page.rs`, `client/src/settings.rs`): the page and the way back,
  the theme, defaults for new threads, providers with their state, on/off and signing in again (`app/sign_in.rs`,
  `sign_in_view.rs`), scheduled tasks. The pages are listed in `settings_list_view.rs` (`GROUPS`).
- A task's gate script is typed in the editor where the server runs them (`scheduledTaskGateScripts`); only the form sends
  one, and only when it was changed. The agents' tools neither take nor change it, and cannot move where it runs
  (`talia-schedules.md`).
- Scheduled tasks started by a webhook: "On webhook" in the editor with upstream's fields (`client/webhook.rs`,
  `app/webhook.rs`, `webhook_view.rs`), the address with copy and "Rotate" (asks first), and "Deliveries" in the
  row's menu (`client/deliveries.rs`, `app/deliveries.rs`, `deliveries_view.rs`). What the form saves, the address,
  and an outcome's name and colour are compared with the web app's code (`tests/upstream/webhook.mjs`). The address
  and a signing secret are in no log; a delivery is plain text and in no `Debug`. Left out: the hosted service's
  address setting and its notes, and an administrator's ban of webhooks. Under an address that comes by Talia
  Connect stands whether requests are held while the machine is off (`Main::webhook_delivery`); the machine is asked
  for that as long as the dialog is open. Upstream's link to the switch is words here: it would lose what is typed.
- A session without `orchestration:operate` (or one not heard of yet) finds New, the switch, the row's menu, Save
  and "Rotate" locked.
- Open from row 25: adding, renaming and removing a provider's account. `app/providers.rs` and `providers_view.rs` are
  empty places for it; ask the lead whose they are. Code there that deletes an account or stores a key is reviewed first.
- Rune names an element without a key by its place among its siblings. Give a key to whatever holds a button or a field
  and comes after a part that is only sometimes there, or a press or a key arriving with that part is lost.
- `app/tests/it/still.rs` fails when a control is at another place than before. It sees only the states a test draws and
  then waits for, and cannot tell apart two controls of one name under the same keys. The one-frame case (a release
  handled in the frame that brings the news) stays possible for anything without a key.
- A new key changes the path a test clicks (`"code-0/copy"`): two shapes of one thing (a diagram and its source) are
  built alike instead.

## Issues

The issues page (`issues_view.rs`, `app/issues.rs`, `client/issues.rs`) and one issue beside its list or beside a thread: list, search, filters, sort, comment, close and reopen, labels, assignees, reactions, title and description. In a narrow window the issue stands alone with "Back to issues". Saved views are one piece any list can use (`ViewsPage`, `saved_views_view.rs`); they and the last filter are two files in the app's folder.

The panel beside the list of Issues and of Pull requests has a row of tabs (`app/pages/panel.rs`, `pages_view/panel.rs`): every issue and pull request opened there stays until it is closed by its cross, the middle button, the key that closes a tab or the tab's menu, and is dragged to another place. A pull request that the Issues page names (a linked row, a link in a text) opens in that page's panel. As in the web app the tabs are not kept over a restart; only what was chosen is.

A session without the source-control write scope is offered no change to an issue (the composer says why), and one that may not operate is offered no link to a thread.

As in refurnish the state of an issue is a button in its head, with the ways to change it in a list, and the comment field stands at the foot, under what scrolls.

Surprises: the web app has no "start a thread from an issue". A multi-line field of rune posts on Return unless `return_inserts_newline` is set. A refusal in `main.notice` is only drawn in the message field, so a page has to draw it itself.

Only tried with scripted answers, not against a server with a fake GitHub: reactions, rewriting title or text, assignees.

## Settings beside the threads

As in the redesigned web app (`_chat.settings.tsx`, `SettingsColumn.tsx`): the settings stand in the place of the
panes, which stay drawn and do nothing (`inert`), and the list of the threads stays usable. A press on a thread, a page
or "New thread" leaves the settings (`App::leave_settings_for`); while a form of a page is not saved the list asks first
(`settings-unsaved`). Under 768 the settings take the whole window.

- They begin with the list of the pages (`settings_list_view.rs`), each with its state. With at least 1280 beside the
  threads (1024 without them) the list stands at the left of the page, without the states.
- The arrow, Escape and Back go one step back (`State::trail`, else `Page::parent`), from the list out of the settings;
  the cross leaves from anywhere.
- Where the settings close under the keyboard, `let_settings_go` lets go of it first: else Rune hands it to the nearest
  button (its focus rescue), and `away` no longer gives it to the message field.
- The search draws the found rows themselves: the page is drawn whole and its row `setting-<id>` taken out (`taken`), for
  the pages in `ROWS`; what waits for something that only its page asks for is a line that leads there (`stands_alone`).
  Every shortcut of the Keybindings page is found as `keybinding-<command>` and leads to its line.
- For whom a page is stands over it as a sentence (`settings_scope_view.rs`, `SettingsScopeSentence.tsx`): "Applying
  settings for [project] on [machine] in [checkout]", each part a menu, with a search from seven lines on. The copies of
  one repository are one line, named with their machines where two are called the same. "in" is there when the machine has
  several folders of the project; unlike the web app it has no "All checkouts" but on Scheduled tasks, since a change here is made in one.
- A machine that is away says "Offline" in the menu, "All environments" names those it leaves out, and a page about one
  that is away says "Reconnect ... to change its settings." in place of its rows (`away`).
- Under a value that is not the default stands "Default: ...". "2 project overrides" opens to the projects, what each
  has, the way to its settings, and "Reset all" (`preferences_view::overriders`). They are those of the machine the page
  is drawn from, also under "All environments", and only they are reset. Of a setting of several fields only the row's
  field is compared and put back (`preferences::take_over`).
- "Open thread details by default" is the start for each thread; what the button does holds for that thread until the
  app is closed (`details_put`). "Show words while dictating" is of the device. Two rows of refurnish are left out:
  "Glass opacity", since nothing here is see-through, and "Composer context", which nothing in refurnish reads.
- Ours alone: the pages Layout, Reports and Linked machines.

## Settings: defaults, theme, accounts

- The web app's switch "Start from remote" (Worktrees, "Creation") is on that page and, for one
  project, under "New threads" on the Threads page (`threads_page::start_from_remote_row`).
- A Codex the server runs itself is told from the user's own by the way `chatgpt-change-account` in its sign-in
  state: both have a way `chatgpt`; one that is set up as `managed` is told by that too. Its card lists the saved
  ChatGPT accounts.
- The rows carry the web app's setting ids (`preferences_view::marked`); the search finds them once
  `preferences::BUILT` has `color-scheme`, `default-model`, `fallback-model`, `default-permissions`, `new-threads`.
- Every row this app draws of the web app's list is in `BUILT` (`every_row_drawn_here_is_found_and_gone_to`): a
  new row takes its id there and `marked`, or `around` for a row with a key of its own. A found row of a project
  opens the open thread's project, else the first; "Git fetch interval" is in a dialog, so the row that opens it
  is marked.

### A model in a setting

A setting opens the message field's own list (`model_picker_view.rs`, `model_options_view.rs`). `app::model_picker::Place` says what one place may offer
and what a pick does; `model_place_view::controls` draws its two buttons.

- Every function of the list is told `Whose` it is. A setting's list has a state of its own (`settings.picking`), so a pick there cannot reach a thread or its
  draft, nor the other way round.
- `Place::read` is asked again on each draw: a favourite marked in the list, or an account that comes meanwhile, is there at once.
- The list of a setting is modal, as every list of the settings: Tab stays in it, and the keyboard goes back to the button. No command of a thread runs
  there, so its number and next/previous keys are taken by the panel (`list_key`), wherever the keyboard is in it.
- `Catalog::only` filters the button's list and the rail alike. Where only one of the two is filtered, a review guide could be given to a writer of text.
- On a page for every server, a model that one of them lacks, or cannot use for the same job (`Job`), stands dimmed with the reason; those servers' lists
  come with `everywhere::Elsewhere`. `Place::shared` is none where the pick is this machine's alone: a scheduled task, who writes a report, a text task.
  The server that gets a change asks the same again (`take_shared`): "Use this everywhere" at a row goes past the list.
- The keys' mark is on a model, not on a place in the list: a favourite marked meanwhile moves the lines.
- A text generator is in no `providers` of the server. `Main::writers` reads a list in which each that is on stands as a provider, as the web app's
  `useTextGenerationTargets` does. The rules are the client's `writers.rs`, compared with the web app's code. Their models are asked for when the
  providers page's form or a page with such a setting (Threads, Source control, Voice, Reports) is opened, and for those
  four pages also when the server is back; a list that failed only then again.
- A single model may write no text (`supportsTextGeneration` on the model). It is left out wherever a text is written. Where it is the choice,
  `Catalog::writer` shows another of its account, as the web app does (the server may write with another account); the setting keeps what was chosen until a
  person picks.
- Where the account or generator of a choice is off or gone, `writers::in_use` shows the next in line, as the server resolves it. Where none of the line can
  do the job, the first account offered is shown, as in the web app, though the server may take another. The text model stays named, as the server itself
  replaces that one.
- On the page of a project, its settings and accounts are read through `Main::project_config` (`project_accounts.rs`, the web app's
  `resolveProjectSettings`): an account that the project has off is not offered. A choice of the project's own on it does not count; what writes a text goes
  to the next in line, and a default model for all stays named with "… is turned off." The fallback and the voice's cleanup are for all projects.
  A new thread and a new task take the default from there too (`threads::configured_model`). A thread then moves off an account that is off (`moved`). A
  task's form keeps what was chosen, and shows and saves another where that account is off for its project (`Main::form_model`), as the web app's does.
  What it starts with is `schedule_form::first_choice`: unlike a new thread's, never a model that is hidden or older. To press that one is no choice.
  The message field's list leaves such an account out too (`Main::offered_in`); the server refuses a message on it, so a thread that is on one is shown and
  sent on another of its program, or of any where it can be handed over (`moved`). With none that fits it stays named, and the server refuses. A send to
  several models starts none while one's account is off.
- The server tells of an account as on while any project has it on. So a page and a list always go by the settings, "all projects" too.
- `Place::clear` puts a line before the models that stands for none of them ("Any with usage left").
- No "Add provider" there, and a provider's setup only for the default, the text, the source control writer and a project's model, as in the web app.

## Browsing the project's files

`client/src/browse.rs` and `client/src/file_look.rs`, `app/src/app/browse.rs` (and `browse/`),
`app/src/browse_view.rs` (and `browse_view/`). The web app's `FileBrowserPanel.tsx`,
`ProjectFilePicker.tsx`, `ProjectContentSearchDialog.tsx` and `FilePreviewPanel.tsx`.

- The line a link points to keeps the colour of changes (`Look::modified`) while its file is open, in the editor
  and in the list of lines (`browse_view::marks`, `fileLinkReveal.css`). The pane of Files gives "Search files" the
  keyboard whenever it gets it (`surfaces::field`).
- "Default diff file state" also acts on the diffs that are open (`Open::fold_all`), but not on one in which a person
  opened or closed a file, nor on a tool call's, whose files are always open.
- `native/vendor/rune-kit-core` is Rune's kit with repairs its README lists: long words wrap in a
  diff, the stacked diff has one column of numbers, "More unchanged context may be available",
  and what the editor needs for comments between its lines.
- A submenu without room beside its row opens below it, or above, at its full width
  (`rune_kit::popover::beside_or_below`), as Base UI's does. Every `MenuItem::submenu` has this by
  itself; a list made by hand beside a row asks for it (`list_page_view::Lists::beside`).
- Lines around the changes of the checkout open in the Diff tab too
  (`Main::read_diff_context`, `review.getDiffFileContents`); of a turn and of a tool call they do
  not, as in the web app. The kit forgets `set_unknown_rest` with each `set_files`, and what
  was opened too: `draw_diff` opens it again where the patch is the same (`gap_folds`). A line
  that was opened takes no comment, unlike in the web app: a comment quotes the patch.
- "Files" is a tab of the panel and the tree beside an open file: filter, git's marks, ignored
  files, the entry menu. ⌘P goes to a file, ⌘⇧F searches in all files and opens at the line.
  A folder is listed when it is opened; only the rows in sight are made, and the rows are worked
  out when the tree changes (5,100 of them took 8 ms in a release build).
- The tree stands beside the file where both have their least, 160 and 256 points
  (`browse_view::SIDE`), under one head for both; on purpose not as the web app, which has them side by
  side from 360 points on and leaves the file a strip. Its
  edge is dragged or moved with the arrow keys, and its width is kept on this device
  (`t3code.fileExplorerWidth`). In a narrower pane the same button opens it in the place of the
  file, which does not change what is kept for a wide one (`Pane::browsing`). The file is only hidden
  then (`El::hidden`), so it is at the same lines afterwards; what a viewer is told of its size is
  0 meanwhile, and not taken. Another file begins at its top (`Main::file_turn`). Nothing is heard of a hidden
  file, whether the button hid it or a pane made narrower (`Main::hush_behind_tree`): a film or a sound is paused
  and stays so, and a web page goes on as it was. On a Mac its media are suspended
  (`WebView::suspend_media`), on Linux it is muted and runs on. The web app's tree never covers a
  file, and with another tab in front its page is gone, as here.
- Over a file: ⌘F with Match Case, Whole Word and Regexp, word wrap, copy, download, "Open in".
- Comments on lines: "+" beside the line under the pointer, or a press or a drag over the
  editor's line numbers. The record is the diff
  comment's (`client/src/review.rs`), under `file:<path>`, and it moves with its lines as the
  file is typed in (`tests/upstream/review.mjs`). Each stands under its last line
  (`Main::comment_rooms`, the kit's `line_room`), as a tinted strip whose bin shows under the
  pointer. The kit wants a room's height as a number, so
  a card is drawn at a guess first, says its own height and is drawn again.
- Different from the web app: a regex with lookaround finds nothing (`regex`).
  There is no "go to line" field, as the web app has none: links and search results do it.
- Not built: "Quote" and "Comment" over a text selection (only the line numbers start one),
  comments on a file that is only shown (cut off, outside the project). A file starts as the
  setting "Word wrap" says; its own switch is not kept.
- Surprises: `virtual_rows`' key replaces the row element's own; scene names are one flat list,
  and a second scene of a name is silently never drawn.
- `app/browse/head.rs` and `browse_view/head.rs`: the head of an open file. Its path is in steps
  (`FileBreadcrumbs.tsx`); the arrow after a folder lists what is in it, and a folder in the list
  goes on in the same list. A press on a folder's name shows it in the tree: there is no page of a
  folder as in the web app. "Open in" has the list of the editors, whose own icons are not drawn.

## A PDF in the file view

`client/src/pdf.rs` (layout and search, the web app's `pdfLayout.ts`; `tests/upstream/pdf.mjs`
runs its code), `app/src/pdf/` (the process that reads it), `app/src/app/pdf.rs`,
`app/src/pdf_view.rs`. The web app's `PdfViewer.tsx`.

- Drawn by `hayro` 0.10 (MIT or Apache-2.0, pure Rust, no system library; about 7 MB of a
  stripped binary, the standard fonts and CMaps in it).
- A document is its pane's, as the file and the table are: its own worker, search, zoom and
  place, so PDFs stand beside each other and beside their conversation. Places kept for later are
  common to all panes. What comes back (the worker's words, the address, the bytes) goes to the
  pane whose document has that number, not to the one with the keyboard.
- A PDF is a file anyone may have made: the app runs itself as `--pdf-worker`, one for the open
  document, and gives it the bytes and the password through its standard input. The worker gets
  none of the app's environment and starts in `/` (Unix). It is killed when the view closes and
  when an answer takes too long (30 s to open, 20 s a page, 10 s for a page's text), and it ends
  itself when the app does.
- A separate process protects the app against a crash, a hang and a file that wants all the
  memory. It is no sandbox: it has the person's rights, so a parser that a file had taken over
  could read their files and use the network.
- Memory: on Linux the worker holds itself to 2 GB of address space (`setrlimit`, through
  `rustix`) and puts itself first for the out-of-memory killer. On a Mac count on no limit:
  Apple's `setrlimit` page does not list `RLIMIT_AS` (it lists `RLIMIT_RSS`, which XNU's header
  makes the same number), and XNU refuses a limit below what is already mapped, which there is
  often more than 2 GB. Not tried on a Mac. Windows has no limit.
- A page over which the worker is lost is given up, and a new worker takes the rest; a document
  that has lost 8 is given up, and so is one lost while opening, with "Try again".
- The worker is started from `/proc/self/exe` on Linux, so a replaced program file does not
  matter. Elsewhere a program file that changed since the app began is not started, with words.
- Limits: 64 MB (the most the app reads of a server), 2,000 pages, 8 million pixels and 8,192 a
  side for a page, 200,000 characters and 20,000 pieces of a page's text, 4 MB of text searched.
- The bytes come from `assets.createUrl` `media-file`, so another machine's file works.
- Page number, previous and next, zoom and fit width, ⌘F by matching pages, text marked by
  dragging and copied with ⌘C, the password prompt, "Save file".
- Different from the web app: links in a page do nothing; no double or triple click marks a word
  or a line; no pinch zoom; the zoom and the place are kept only while the app runs; a file that
  changes while shown is read again when it is opened again. No "Load anyway" above 50 MB: up to
  the limit it is opened. Text cannot be marked over a page break. A page whose text cannot be
  read is left out of a search, where the web app says it could not search.
- Surprise: `hayro` draws only a whole page, so a large zoom is a large picture.

## Settings of Chat and General on this device

Image resizing, opening at the last message, tool calls in the chat, time format, usage shown as
consumed and the question before archiving are rows of `preferences::TABLE`.
`app/preferences.rs::apply_preferences` hands them out and folds every pane again;
`tests/it/settings_chat.rs`.

- The clock format and "used or left" are per UI thread (`client/time.rs::use_format`,
  `client/limits.rs::use_consumed`), so whatever formats a time or a share follows.
- "System default" reads, on macOS, the two `defaults` switches and then `AppleLocale` (an app
  started from the Finder has no `LANG`); elsewhere `LC_ALL`/`LC_TIME`/`LANG`.
- A picture that has to be written smaller is made on a thread of its own
  (`app/settings_chat.rs::take_picture`): a send waits for it as for a file that is being
  uploaded, and it lands in the thread it was given to. A window without a waker (scenes,
  tests) does the work at once.
- "Zen" tool calls show one line under "Working" taken from the answer; it approximates the web
  app's live thought line.
- The notice of a low limit stays in "left", as in the web app.

## Letting other devices in

Settings → Sharing & access: `client/src/access.rs` (the plain `/api/auth/…`
requests with this session, the fold of `subscribeAuthAccess`, scopes and
words), `app/src/app/access.rs`, `access_view.rs`.

- A pairing code is a `Secret` (no `Debug` output), kept only while the page is
  open and the link holds. The link's text is drawn as secure revealed text, so
  it is in no element's name, value or `Debug` output.
- Changes are not sent without a connection (the page says so and the buttons
  are off); nothing is sent twice. When the server wants a new pairing, the codes
  are dropped and the lists are hidden.
- A link's time is counted by this app's clock from when the link was first
  heard of. The web app compares the server's `expiresAt` with its own clock;
  here a wrong clock on either side does not end a link early or keep it.
- A session without "View access" (or one whose stream was refused) is shown the
  links made here, until they end.
- Two devices of one name are told apart by the row's own line (details, last
  seen, pairing date), which the question before revoking repeats.
- A link names where this app reaches the server, or an address the server
  lists in `directEndpoints`; a loopback address gets no QR code, as the web
  app. The code is made by `qrcodegen` (MIT), as the server's is; a test reads
  it back with `rqrr` (dev-dependency, MIT or Apache-2.0, and ISC).
- Settings, "Phone & browser" (`phone_view.rs`): the page of Talia Connect as a QR code, the steps on the phone,
  and whether this computer is reached there. It is `PhoneSection` of the web app's welcome, where the code leads to
  upstream's own app. The code holds the page's address alone. While the page is open, this computer's server is
  asked as for the setup after a sign-in (`look_at_own_link`), and nothing heard before that is shown as now.
- Not upstream's: a link can also name the machine's Talia Connect address
  (`tunnelHostname` of the link state, which the server says only while the
  tunnel is open; asked every 30 seconds while the page is shown). It is offered
  only while the last answer is of this connection and this opening of the page,
  and while nothing is being switched. The person chooses it for each link anew;
  a machine that the app reaches over the account has no other address by itself,
  so there the link waits for the choice. Beside it stands that the link lets in
  from anywhere and that "Require approval for new devices" does not ask for it.
  A link with "Configure relay (admin)" is not offered it, as `talia pair
  --connect`. The made-up address that a machine of an account is saved under
  (`.connect.invalid`) is never in a link. If the tunnel closes, the link names
  the address before it again, or none. An app that was itself paired at the
  Connect address does not take it for an ordinary one either: it is known by
  the last one the machine named, whatever became of it, and before anything was
  heard by its form (`<stage>-<16 digits>.<zone>` over https). The zone is not
  looked at, since only the service knows it. So on a machine linked with another
  service (T3's) such a link has only its code.
- Unlike the web app: revoking a device asks first. The web app has no button
  for this app's own access and the server refuses it; so there is none here.
  Neither has a way to rename a device.
- Network access is shown, not switched (`client/src/network.rs`,
  `network_view.rs`): the web app has the switch only in its desktop app,
  which starts the server, and no call changes what a server listens on. The
  app says where the server is changed (`--host`), as the web app does in a
  browser. Who reaches the server is read from the session's
  `auth.policy` and `directEndpoints`; talia's own tunnel is in neither.
- "Tailscale HTTPS" is a switch for the server on this computer alone
  (`app/tailnet.rs`, `client/src/first_run/tailnet.rs`), for a session with
  `environment:maintain`. The app runs the server's program (`talia service
  tailscale`) and never asks the server, so a paired device cannot do it. For a
  server of this app the choice is `servePort` in `local-server.json`, and the
  supervisor ends the server and starts it with `--tailscale-serve`; a service is
  installed again with that alone changed; one started by hand has the switch
  greyed. "Yes" acts only on a port that was looked at: before that the button
  says "Check". Return in the field of the port only looks at it, whatever was
  found; the server is opened by the button alone. The row reads the server's
  note of its route (`userdata/tailscale-serve.json`) every two seconds and says
  when one from before is not down yet, and why. "Off" of a service waits until its file was
  read for lines of somebody's own, or says that they are not known.
- "Use in another app (MCP)" (`client/src/mcp_apps.rs`, `app/access/mcp_apps.rs`,
  `mcp_apps_view.rs`): the web app's apps, steps and approval code, without the
  brands' logos and with talia's name. The web app opens it only over T3
  Connect. Here the URL is that of the machine's Talia Connect tunnel once the
  machine was reached there, else the one this app reaches the server at, when
  that is HTTPS or loopback. Without a public address only the apps run by
  commands and "Something else…" are offered, and below them stands what the
  others need, with the row "Talia Connect" of the page itself, so there is one
  switch with one set of rules. "Check again" has the machine look at its tunnel
  (`POST /api/connect/reachability`); without a press it is asked every five
  seconds while the dialog waits. If the tunnel closes under an app in a cloud,
  its step gives way to that part: "Open in Claude" never opens with a local
  address. The way in is the same as before: the tunnel already let `/mcp` and
  its sign-in through (`talia-server/src/tunnel.rs`, `OPEN`), and the code is
  what gives access. App links of their own schemes are not opened. The line of
  linked machines and managed-policy refusals are not built.

### Devices of Talia Connect

`client/src/connect_devices.rs` (rules, against the web app's own code:
`tests/upstream/connect_devices.mjs`), `app/connect_devices.rs` (the watch and the messages), the
rows and the question in `access_view.rs`, the switch in `access_extras_view.rs`.

- Every connected server whose session has `access:read` and `access:write` is followed by its own
  screen, shown or not (`check_connect_devices`, over every new connection). The page follows the
  same stream for itself, as it also serves a session that may only look.
- Approving the wrong device: a press carries the request's id and the code that was drawn, and
  counts only while the list has both; the server binds the id to one key. After the requests, the
  rows above them or the messages on the window changed, "Approve" and "Deny" take no press for the
  time of a double click (`Main::approves`, by the window's clock). A new request goes under those
  that wait already. A name loses its invisible, blank and direction-turning characters and all but
  three marks on a letter; one with nothing left is called by the next thing known of the device.
- A stale list: rows take no press and messages go from the moment the connection is lost until the
  server has sent a whole list again, not only until there is a connection.
- What was seen is kept as the web app keeps it (`t3code:connect-devices-seen-through`): up to when,
  by the server's clock, for each server. A first look announces nothing.
- The question before "Revoke" says that a device has to be approved again only where the switch is
  drawn on. While the switch is being changed, or its last change was not confirmed, it says that
  the device may come back and has the tick; with the tick, "Revoke" waits for that answer.
- The switch stands under "Talia Connect". Unlike the web app, which shows it only with an open
  tunnel, it is there for every server that knows the setting: whoever wants approval turns it on
  before the first device can come, and not after. Unlike there, too: revoking asks first also while
  approval is on. The message of new devices stays while a server is away. A request whose message
  was closed is not asked about again after a new connection (it stays on the page). An answer that
  came too late is said, in the words of the app for phones. The time of a request runs from when it
  was heard of, as with links.
- The question about "Revoke others" says both what pairing links and what Talia Connect devices do.

### While Talia Connect is out (`connect/outage.rs`)

The machine's half and all of the limits are in `talia-auth.md`. The app asks the service first at every
renewal, and the machine only after no answer or a 5xx, at the address that the last session is from, and
only a machine that announces `connectOutageRenewal`. Such a machine is also asked when the service has
said nothing for 15 of the 30 seconds that all of it may take; if it does not go on, the service has the
rest of them.
The machine can need seven seconds to be sure of an outage, and the app gives each request ten (`PATIENCE` in
`connect/web.rs`): a test holds the one against the other.
Through the tunnel it is the same, with a machine that announces `connectOutageTunnel` too. Where the tunnel
is only the service says, and the list of the account is not on the disk: so the session of the tunnel is kept with
its address (`Lasting::of_account`), one for each machine, and the last one counts. It is asked who it is before
anything is sent there. An app from before does not ask at a tunnel, and leaves what it does not know.

"This machine lets this device in without it until …" stands there while any way to the machine goes on: each
address has its own mark, with the end of what it gave last, so one that says no, or that nobody asks any more, takes
only its own away. The account wakes the app at each such end (`Inner::wakes_at_ends`), as nothing else happens then.

- What it goes by is the last session that the service vouched for, one for each address. It lies beside
  the sign-in with the same protection (`connect.json`, on a Mac the Keychain's `talia-connect-sessions …`)
  and is not written anew during an outage. It goes with the sign-in, with "Remove", and with every no.
- A no: of the service to this machine or to this device (also in the middle of the day), a list of the
  account without the machine, and a service that says that it was closed (503
  `managed_endpoint_not_configured`). It ends an open connection too (`Machine::over`). A 4xx in nobody's words, a
  redirect or an unreadable page is neither a no nor an outage: nothing is asked and nothing forgotten.
- A 401 at an address of the machine only ends the questions at that address, until the service vouches for
  this device there or the app starts again. Another computer can have the address by now, and the id that
  it says is no secret. The machine itself says no at each of its addresses.
- "Pair directly" is greyed then and says why; so does the refusal of a new link or an approval
  (`http::WITHOUT_CONNECT`), and the dialog of a scheduled task with a webhook, whose "Save task" and "Rotate" are
  greyed (`webhook::WITHOUT_CONNECT`). A task that is turned on is refused by the machine, and the refusal is
  shown. All of it is lifted by the first yes of the service, which the app asks for when the session is
  renewed: up to about ten minutes after the service is back.
- It is said without opening anything: in the machine's row under Environments and in the account's list
  ("This machine lets this device in without it until …"), and at the machine in its list of clients.

## Settings, Tools: MCP servers

`client/src/tools.rs`, `app/src/app/tools.rs`, `app/src/tools_view.rs`. The web app's
`settings/ToolsSettingsPanel.tsx` and `McpServerDialog.tsx`; `tests/upstream/tools.mjs`
runs their logic.

- List with state, add, edit, switch, remove, sign in and out, and taking over a
  server from an agent's config (the dialog, filled; nothing is added until saved).
- A secret is in a masked field, goes in one `server.updateSettings` marked
  `Call::private` (its payload is not in `Debug`) and is emptied if that fails.
  Unticking "Secret" shows what was typed and keeps it, as the web app does; a
  saved secret is never here to be shown.
- A change reaches agents that start afterwards; one that already runs keeps
  its servers, as the server has it, and the page says so.
- A dialog can be older than the settings. A save of an edit is held against what
  is there now: a changed transport is not sent ("changed elsewhere"), since a
  kept secret that is gone would be stored empty. The web app sends it.
- Beside the web app: the dialog shows the whole command, a row has a switch,
  and "Turn on MCP gateway" stands where the web says to open Labs.
- Rune's `TextArea` sends on Return unless `return_inserts_newline(true)`.
- "Needs attention" lists the servers agents could not start, each with its
  provider's sign-in (the session's, `provider.mcpSignIn.*`), its thread, and a
  "Remove" that takes out the environment's server, the project's, or switches
  the agent's own off for talia. The sidebar's Settings and the settings' own
  navigation point at it.
- A project's own servers have a section each. The web app shows it for the
  project the settings are scoped to; the native settings have no such scope, so
  every project that has servers is listed, with its folder. They are signed in,
  signed out and removed, not added or edited, as in the web app.
- "Added", "Saved", "Removed", "Signed in" and "Signed out" are toasts.
- What Codex was told to always allow is folded away at the end: the tool, the
  project and the provider of each, "Revoke" and "Reset all".
- Missing: what a managed policy locks, and the page does not ask whether this
  connection may write the settings (a refused change says so).

## The list of models

`client/src/model_list.rs` is the web app's `ModelPickerContent`, its search
(`model_search.rs`, `rankModelPickerSearch`) and what is said of models that need
an update (`model_list/update.rs`); `tests/upstream/model_list.mjs` records the
web app's answers. `app/src/app/model_picker.rs` is the state,
`model_picker_view.rs` the list, which the message field and a new thread share.

- Favourites are the server's `settings.favorites`, so they outlive a restart and
  the web app shows the same.
- The open list, of this and of the other menus of the field, belongs to its pane
  and closes when the keyboard leaves it.
- A search field of a menu that is not a dialog is not focused by `autofocus`:
  whoever opens the list calls `tx.focus_when_shown(SEARCH, false)`.
- A provider that is not ready has a tab that says why (the web app disables it
  and says it in a tooltip).
- Missing: the "+" of the rail and the entries that set a provider up, models
  found in a workspace, the numbers beside the rows, telling apart two equal
  initials.

- No line is marked when the list opens or its tab changes, so Return changes nothing; an
  arrow, a search or the pointer marks one, and the pointer takes its mark with it.
- A level that works by a word in the prompt (Ultrathink) is in no list, and one that was
  saved counts as the default (`Choice::typed`).
- The effort button (`effort_button.rs`) adds "Fast" or "Ultrafast" and a sign for Ultracode; its
  hint says all of it. Its words are refurnish's: "Normal" for a model at its usual speed that has
  no level, "Options" for one that has only options of other kinds.
- "ultrathink" in the message is the level of a model that has it: the button says so. In the text
  the list is locked with a line why, and the keys do nothing; as `Ultrathink:` before it, it goes
  when a level is chosen. The list is as long as the window has room for; where it hides more it
  fades at that edge and has a scroll bar. The usual level has a "Default" badge.
- A model that its program does not have now (`Shown::unavailable`: an account that is not signed in
  has none) has an "Unavailable" badge, and the effort button and its list tell the options that were
  saved (`Catalog::saved`); they cannot be changed. Checked against refurnish's own code
  (`saved-options.json`, `model-button.json`).
- The access modes are a strip of signs, with the name and the words of the one the pointer or the
  keyboard is on under it (`ComposerPermissionsSection`). Missing: the modes that refurnish shows but
  switches off with a reason (`runtimeModeLimits`).
- A pick of an option keeps every option as it stands (`many::complete`), as the web app's does.
- Under a message that went to another model, account or effort stands from what to what
  (`model_switch.rs`, from the message's own `modelSwitch`). The web app folds a context handoff
  into that line too; here it keeps its own row. A thread of another machine does not show it.
- Missing: the options last used with a model, which the web app gives a newly picked one, and
  the button's "Ultrathink" while the word stands in the prompt.

### One message to several models

Shift and a model, in a new thread of a repository (`useMultipleModelSend.ts`;
`client/src/many.rs`, `tests/upstream/many.mjs`, `app/src/app/many.rs`). One press
sends one `orchestration.launchThread` for each model, each once, with the same
words, files and pictures. Every one gets a worktree of its own.

- What the server may have (any launch that went and was not answered with
  success) is remembered: the same words go to that model again only after "Allow
  retry". That memory is not kept over a restart.
- The models that failed stay chosen, and the words come back into an untouched
  field; else "Restore prompt" holds them until the field is empty.
- The web app starts each with `startTurn` and a bootstrap; talia has
  `launchThread` for the same. No launch carries `bootstrapThreadDisposition`
  (talia does not read it), so a launch that went counts as perhaps running.
- Missing: the pull request of the branch is not linked to the started threads.

## What happened in a thread

`client/src/events.rs` (who sent a message, a failed run, notices, context chips) and `app/src/events_view.rs`
(their rows). Scenes `events` and `events-senders`.

- A turn that a watch or a subagent started says so; a watch of pull requests is counted and opens to each one's
  facts and checks, and "Open subagent" opens its thread.
- A made thread is a line among the work and, after the turn, a card under the answer.
- "New session" and "Thread moved" stand before the message that began them; a usage limit says when to retry; a
  notice a turn repeats is one row with a count.
- A message of an agent or a scheduled task is one line until it is opened; one of the server or a guest says who
  sent it; a long one of the user is cut, with "Show full message" (by its count of lines: the height is not known
  before it is drawn).
- Context is a chip in the words. A file, a thread, a pull request and an image open; a terminal excerpt, a part
  of a page and a skill (what it is for, "View instructions") show under the message, all together, where the web
  app has a popover for each. A machine's chip opens nothing, as in the web app.
- A line of a scheduled task names the task, and "Open automation" opens it; the list of tasks is followed while
  such a line is shown. A task that is gone says "Task unavailable".
- Warnings of a running turn are a chip on the "Working" line, which opens their list.
- A run whose workspace could not be prepared has "Retry" on its error or interrupted line, and the failed
  banner's "Retry" prepares it again instead of sending the message again. A refused retry says "Could not retry
  workspace preparation" with the server's words (the web app only logs it).

- A message's files are cards above it (name, ending and size; "Pasted text" for pasted words), each with
  "Download"; past four, the first three and "Show N more". Words that only name the files get no bubble. A card
  or a file's chip opens a tab of the right panel (`app/attached_file.rs`, `attached_view.rs`): text (the first
  1 MB), Markdown drawn with a switch to its source, a picture, a video or a sound in its player, an archive, a
  database, a font, a workbook, a presentation or a Word document in the File tab's own viewer, or "No preview
  for this file" with "Download", with "Copy contents" and "Save file". A chip whose file or picture did not come along is grey and does nothing. Scenes
  `events-files` and `events-file-open`.

Left out on purpose: in the panel no drawn HTML, CSV table or PDF, no streaming of
texts over 1 MB, no word-wrap switch, no "Add to chat";
chips have no tooltip (name and size, "This context is no longer available."); the terminal, page and skill
popovers are one list under the message; "Sending…" cards of a message not yet stored are not shown; the sign-in
of an MCP notice follows the card of row 38.

## Settings, Secrets

`client/src/secrets_page.rs`, `app/src/app/secrets_page.rs`, `app/src/secrets_page_view.rs`. The
web app's `settings/SecretsSettings.tsx` and `SecretProviderDialog.tsx`;
`tests/upstream/secrets_page.mjs` runs their logic.

- The providers (1Password accounts, the one kind there is): list, add, edit, and remove with what
  still reads from one. The page is in the list and the search only for a server whose
  `featureFlags.secretProviders` is on, as in the web app.
- No secret passes through the page: a provider is a name and an account, and the server reads
  values itself. The app now asks for `settingsSecretReferences` when it connects, so the server says
  which field reads from which provider instead of "••••••".
- Settings → Providers picks a provider as the source of a variable: a sensitive row of
  "Variables" and a key the driver asks for by name have "Value" or a provider beside them
  (`app/providers/sources.rs`, `client/providers/reference.rs`; the web app's `SecretSourceInput`).
  A picked provider applies once a 1Password path is committed; "Value" takes the reference away
  at once. The check beside a saved path asks `server.checkSecretSource`. The server reads the
  secret; the app holds only the provider's id and the path.
- The same select and path, from one component (`secret_source_view.rs`), stand beside a
  provider's server password and API key (the add-provider dialog and the card) and the GitHub
  host token on Source Control. A session that lacks a right for `server.checkSecretSource` sees
  the check disabled with "You cannot check secrets on this environment".
- Managed policy on Tools: a locked server, adding one, and the agents' servers that are off are
  inert with "Managed by <organization>.". talia's server sends no `managedPolicy`, so this shows
  only against upstream's.
- The form of a text generator has it on its API key: the path is checked and saved by
  "Connect", and a key that is read from a provider shows its provider and path when edited.
- Not built: the native app has no dialog for a usage-limit source and no editor for an Expo or
  Simlock device host, so there is nothing to add it to. Voice keys are not here (the web app has
  no source select on them).

## Looking closely at pictures

- `client/src/pictures.rs` (where an answer's, a tool's and a viewed picture come from), `app/src/app/viewer.rs` and
  `viewer_view.rs` (the viewer: the thread's pictures with next and previous, the zoom of a file's picture, copy, save,
  add to chat), `app/viewer/closer.rs` (how large the opened one is, and what a press, a drag, a pinch and the arrows
  do to it), `app/drawing.rs`, `draw.rs` and `draw_view.rs` (drawing on a picture of the message being written).
- The viewer goes when the settings, the usage, a page or another thread comes in the place it was opened from, or
  another pane or server gets the keyboard (`tick_viewer`), as upstream's does with its route. One with a drawing that
  is not saved is not closed for that (upstream loses the drawing); only another thread in its own pane still closes
  it (`forget_viewed`).
- The other dialogs of a thread or a page (`over_the_panes` in `lib.rs`) are not drawn while the settings or the
  usage are open, and come back with what was typed in them. "Add project" is no thread's: it stays, over
  them, as in upstream's command palette.
- A dialog of a thread or a page is drawn, and acts, only while that is in front (`link_dialog`, `checkout_dialog`,
  `plan_save`, `Picking::from`, `view_editor`), whatever led away; then it waits with what was typed. Upstream
  closes it and loses the words. "Go to file" and the search in all files are closed, as there.
- The viewer calls a picture of an answer by its own words (`![words](…)`), and by its file's name where
  it has none (refurnish then says "image"). It is saved and added to the chat under the file's name.
- A picture with a web address is got when its answer is laid out, without credentials (`http::foreign`). Nothing
  else asks a foreign server.
- What is drawn on a picture goes to the message it was opened in (`Open::message`): a chip that was copied puts the very
  same picture into two.
- A Mermaid diagram and a file's picture open in the same viewer (`Origin::Diagram`, `open_file_picture`). A diagram
  is copied as the picture that is on the screen and saved as its SVG.
- "Open in …" over an open file follows the thread's folder (`app/open_in.rs`): a file of another
  computer opens in an editor of this one over SSH, and where there is no way there the button is
  dim and its list says "No SSH route to …"; where there is no editor, "No installed editors
  found". The menu of a link still opens it on the host, as the
  web app does.
- The viewer looks as refurnish's: the name with "(1/3)", "Add to chat" or "Draw on image" and
  "Close" over the picture, a round arrow at each side. Copying, saving, the path and the file
  viewer are in the menu of a right press (`MediaActions`). Its pictures are the whole thread's;
  refurnish has only those of one message.
- Rune draws only block pictures of Markdown: a picture inside a link stays its alt text.
- The marks are painted into the picture through an SVG of them (`svg-text`, `jpeg-encode`), words in Rune's Inter.
  A picture over 4096 points on a side is not drawn on. The picture is fitted while it is drawn on.
- Under a line of steps, opened or not, stand the pictures they looked at (`Row::Viewed`); one a
  step under way is opening has a place and is not asked for.
- A side chat's and a subagent's pictures are asked through its thread, with paths told from its
  folder, and are kept apart from the thread's (`viewer::kept`).
- A picture that is a file of the host is asked for again when the agent may have written
  (`pictures::written_mark`, upstream's `deriveWorkspaceMutationId`), and got again only if the
  server says the file changed. One that failed is asked for again when its row is new, as the web
  app's are when mounted anew; neither has a button for it.

## Videos and sounds

`client/src/media_relay.rs`, `app/src/clips.rs`, `app/src/app/players.rs`, `app/src/player_view.rs`; scenes `players*`.

- What a message brings and what an answer names (`![](run.mp4)`) has its player in its place. None starts by
  itself. One is heard at a time in the whole window: `clips::begin` counts, and whoever has not the last number
  falls silent, the voice messages and the answer that is read aloud too.
- Who decodes: the system. `AVFoundation` on a Mac, on Linux the GStreamer 1.0 that is installed (Rune opens it
  when the first is played), both through `rune::Player`, which was in the app already for the voice messages.
  No library is added. A sound up to 8 MB that the system cannot read (Ogg and Opus on a Mac) is fetched and
  decoded by the app itself (`AudioClip`); a video it cannot read is a card with "Open" and "Retry".
- They look as the app's file cards and pictures do: a corner of 16, a square grey tile with the sign, grey small
  buttons. A video nobody has touched shows its first picture, its length and one button; its controls come with
  the pointer or the keyboard, in one dark strip. Until then it is hidden with `layer_opacity`: Rune takes what
  has an `opacity` of 0 from Tab and from screen readers.
- A file that is gone says "Video unavailable" or "Audio unavailable" at once, with its caption and "Retry", as the
  web app does for a video. It is asked for again only by that button and by a new connection.
- Where the bytes come from: the system's player gets an address on `127.0.0.1` with 128 random bits for one
  file. What it asks for there is asked of the checked server, so the player never sees the session or the signed
  address.
  Not Rune's `MediaStream`: on a Mac its loader reads one after another on one queue, and "to the end of the
  file" loads the rest whole.
- What came of a file on another machine is kept (`media_relay/film.rs`, `kept.rs`), for the system's player asks
  for the same part anew at every jump, and each time that was two or three ways to the server and back. A part that is here is answered at
  once, and the server is asked for the holes alone. From the press on play the rest is got too, as long as that
  player is there and no other was started; a jump to a part that is missing ends what is under way and goes
  first, on a connection that is open already (`Keys::connect_ahead`). While the player reads several places, as a Mac's
  does after a jump, each request is for what it asked and no more: one that is broken off takes its connection with it.
  A file nobody has started gets no more than its player reads.
- Where and how long: one file for each video, readable by this user, taken out of its folder as soon as it is made
  (`unnamed`), so it has no name and the system gives the room back when the app ends, also after a crash. For all
  servers together 1 GiB at most and no more than a tenth of what the disk has free; the video that was used
  longest ago goes first, then the oldest parts of the same one. Gone with the client: a sign-out, a server that
  is removed or put off.
- Never two states of a file in one: each part says of which it is, and all have to say the same. Upstream says
  nothing of the kind on a video or sound of the machine (no `ETag`, on purpose), so talia's server adds
  `x-talia-file-revision` there; an older server or T3 Code's own does not, and nothing of its files
  is kept. Where a part says another state the address answers 410, and the player stops there: as with any that
  breaks off the app asks for the file again by itself when it was opened a minute ago or more, else "Retry" does.
  What is left: a file written in place while an answer with it is still under way can put new bytes under the old
  state, as with an `ETag`; one that is replaced (written beside and renamed) cannot. An
  attachment is written once and needs none; any other file without a state is not kept. Nothing is kept of a
  server on this computer either: its files are on this disk.
- The server's address of a file lasts an hour. What is here is given for 50 minutes without a question; after that
  the server is asked first (`SURE`). One that breaks off after the hour is asked for again and goes on at its
  second.
- Nothing moves while one loads. A video has its room from the first picture on, 16:9 as in the web app, and that
  room stays as long as the thread is open, also when the video turns out to have another shape or is lost. Its own
  shape, once known, is for the next time (`app/src/app/shapes.rs`, as long as the app runs). The server sends the
  sizes of pictures but none of videos.
- A row is drawn again when its player shows something else (`players_version`), a long sound once a second. A
  video whose controls are gone (2.5 s after the pointer rests) draws its pictures alone; one that stands still
  draws nothing.
- Keys, where one of its controls has the keyboard: K or Space plays, Left and Right move 5 s, Home and End, M is
  the sound, F the full window.
- The waveform of a sound comes with sounds up to 2 MB, which are got whole for it; a longer one has a bar.
- The settings, another page and a server put aside pause them; another thread ends them; a video also pauses
  while the window is not seen.
- The Mac app allows plain http on this machine for this (`NSAllowsLocalNetworking`, `scripts/mac-app`). A
  video with an `http://` address of the web is not played there: it has the card.
- Every player has "Download": of a sent file, of an answer, in the full window, a voice message, and one that
  cannot be played here (`app/media_download.rs`; "Save video" of the right press is the same). The file is asked for
  anew, for an address lasts an hour, and `client/src/media_files.rs` writes it as it comes: `<name>.part` until all
  of it is there, never over a file. One of the web is got as an answer's pictures are, without the session; a web
  page in its place is refused. The web app has only "Save video" in the menu of a right press. How far a download
  is, is not told, only that it is under way. A playlist (HLS) is no player here, so there is none for it.
- One that is opened as a file, or as a message's attachment, plays in its tab (`app/tab_player.rs`,
  `tab_player_view.rs`; scenes `file-video`, `file-sound`), as large as the tab lets it be. The name is taken as the
  disk has it, not as an address. The file is asked for as a picture's is (`media-file`), so it may lie anywhere on
  the host. The tab's player is another than the conversation's of the same file: another tab in its place pauses it,
  and closing the tab ends it. Shown again, the file is asked for again, and begins anew only when the server's
  `fileRevision` is another one. While its tab stays in front, a file that is written again is not looked at.
- **On Linux a video nobody has started is a picture** (`clips/first.rs`, `clips/parts.rs`): `first_picture` in
  `native/vendor/rune-media-av` decodes the first one, and it is drawn as any other picture. The player follows and lies
  over it (`Clip::nears`): when the pointer or the keyboard comes to the video, when it is started, and else by itself once
  nothing has moved for a second (`tick_next_player`): no conversation was scrolled, no thread or page opened, nothing
  plays. One at a time, only one that is on the screen, and Rune gives its decoder back after three seconds as before.
  Where the processor draws the window a video needs the renderer for a graphics chip (`needs_gpu_policy`). The first time
  ever that takes seconds to get ready (Mesa compiles its programs and keeps them in `~/.cache`), so it begins with the
  picture, not with the player: an empty surface lies under it. The processor draws the window until all of it is compiled
  (`warm_film.rs` in `native/vendor/rune-host`), so the app goes on working. Started before its picture is there or before
  it could be seen (`clips::can_show`), a video says "Loading…" and plays when both are; after ten seconds without a
  renderer it is at least heard, and from then on every press begins at once.
  The picture stays under the player for the first five seconds of the film. A player that breaks before anybody
  has started the video is dropped, and the picture stays. Not on a Mac: its player is made at the press.
  Only the relay's addresses: a video of the web, and one whose picture cannot be had so, has its player at once. That
  goes for one whose decoder brings nothing while no byte has come for 15 seconds, for one with more than 4096 x 4096
  pixels, and for HDR and wide colours, which only the player maps to the window's. The picture is kept in a whole part of its size,
  the smallest that is no smaller than it is shown (`shrinks_by`): 480 x 270 of 1080p at one pixel for each point.
- That player reads the file through the same `Parts`, not from the address: what the picture read is there, and
  GStreamer goes to the places it wants. From an address it read a small file with its index at the end whole first. When
  a part cannot be had GStreamer takes it for the end of the file, so `Parts` remembers it and the clip says "failed".
- A file that is written anew while its thread is open is not read from two states. Each part has to say the same size and
  state (`x-talia-file-revision`, which the relay passes on, else `ETag`) and the same `Last-Modified` as the first, and at each press on play its beginning is asked for once more.
  Of this computer's own server, and of files the relay cannot keep, that asks the server. What the relay keeps it answers itself for up to 50
  minutes (`SURE`): a film that is there whole plays as it was, and else the first missing part says that it is another one.
  Where the server does not say the state, the first 16 KiB and, where they are here, the last are compared: a file of the same
  size with both alike is taken for the same. Another one is opened anew from its beginning (`Clip::changed`), with "Loading…"
  until its picture is there. If that changes again, somebody is writing it, and the player reads the address itself.
- Of a video that was started, what is read on and on past 464 KiB comes in answers of 8 MiB. Part by part, a server at 62 ms whose files the relay cannot keep
  gave 10 Mbit/s of 20. An answer goes on over sound that lies between the pictures (`NEAR`): with sound in pieces of a second each
  one was broken off and asked for anew. Each answer says the state of the file; one that is overwritten in place
  within an answer is not noticed before the next.
- What it asks for: 16 KiB, which the relay has from its own first question, then 64 KiB more and, at the same time, the
  index, when the first boxes of the file say that it comes after the film. More only when it is read. GStreamer is told
  the ending (`appsrc:///file.mp4`), or it reads in the middle and at the end to find out what the file is, and decodes with one thread:
  with more it wants a picture for each before it gives the first.
- The system's decoder is loaded while the first part of the file is on its way (`gets_ready` in `rune-media-av`, by the file's
  ending), on a thread of its own: the first time after a start that takes longer than to decode the picture. Not with the start, and
  not for a thread without a video, as it takes about 35 MB. Not on a Mac, where the system decodes in a process of its own.
- GStreamer looks through its plugins once for each user and keeps the list. Where there is none yet, `--player-worker`, a
  process of its own and of the lowest priority, has it made five seconds after the start (`first::prepare`), so nothing of it
  stays in the app. Once for each version, also when it fails (`~/.cache/talia-desktop/players`); then the first video does it.
- Not there: picture in picture, volume, captions.
- What a video nobody has played downloads, at 62 ms and 20 Mbit/s. On a Mac 0.03 to 0.3 MB of 4 or 14 MB, in about
  0.3 s: Rune takes one still picture (`AVAssetImageGenerator`) and makes the player only at the press. That player does
  read on to the end of the file when it is paused, whatever `preferredForwardBufferDuration` says. On Linux, from an address, a small
  recording whose index is at its end was read whole first (4 MB: 1.7 s; one of 14 MB: 0.23 s and 3 MB). GStreamer's
  `ring-buffer-max-size` (2 MiB, with `playbin` for every video from an address) was tried in the whole app and left out:
  the short one opened in 2.6 s instead of 4.4 at 20 Mbit/s, but a long one in 4.0 instead of 2.7, a jump back in the
  short one at 2.5 Mbit/s took 6.6 s instead of 0.2, and in 5 of 9 tries at 20 Mbit/s the picture went away at the press
  on play. With `playbin3` a jump back sometimes stood still for 5 s.
- The Mac's player had the picture and then waited (`toMinimizeStalls`) until 4 to 19 s of video were there. Chromium
  starts with four decoded pictures and 0.2 s of sound, stops when nothing is left, and goes on with one picture more
  each time, up to eight. `native/vendor/rune-media-av`, a copy of Rune's media crate, does nearly that: the waiting is
  off, and one that ran empty goes on when a second is there. Without that second it stopped five times instead of twice
  at 1.5 Mbit/s (a video of 1.75). With the waiting on and `playImmediately` it stopped once, but for 6 to 35 s. With
  rare key frames (one a minute) a jump takes 4 to 5 s until its first picture, in T3 Code too, and nothing of that is
  this wait.
- Never start that player with nothing loaded: in 4 of 34 tries with the line or the server away for 8 s its clock then
  ran on for 12 to 14 s without a picture. After a connection broke it asks again only when told to play or to seek, so
  after 10 s without data the copy seeks to where the video stands. In 3 of 13 tries with the server away that seek
  asked nothing, and it took 30 to 36 s (12 to 16 s else; 23 to 30 s before). After 45 s away it is not back within
  40 s, as before.
- Before the picture came without a player, on Linux without a graphics chip, with the server on the same machine, the first video ever took 2.4 s, the first
  after a later start 1.0 to 1.1 s (one to four runs each), and each one after that 0.15 s. The processor draws such a window until a video needs
  Rune's renderer for a graphics chip, which then runs in software. The first time 1.1 s go into compiling: the
  programs for the window's first frame (0.7 s) and for the video (0.4 s), which Mesa keeps on the disk. What stays
  at each start is the window's first frames, drawn in software on all cores. Tried and given up (#424): `warm_gpu`
  and GStreamer 5 s after the start. The first video ever gained only 0.4 to 0.5 s and later ones nothing, because
  `warm_gpu` compiles neither of the two; and the app held 54 MB more. With a graphics chip nobody has measured it.

## What comes packed

- The socket of a server that is not on this computer is packed (`permessage-deflate`; `client/src/packed.rs`), and so
  are its JSON answers to signed `GET`s (gzip). The web app has the first from the browser. `tungstenite` knows no
  extensions, so `Unpacked` stands under it and gives it ordinary frames. A server that says nothing of it, or a proxy that
  takes the offer out, is talked to as before. Pictures, videos and what this app sends are not packed.
- What is unpacked counts against the limits that were there, 64 MiB a message and an answer.
- On this computer nothing is asked for, but for the small answers got with keys that are fixed to a way: packing 5 MB takes the server 45 ms, unpacking the app 10 ms.
- The text of a thread that is opened again does not come again: see "Without a server".

## When a picture is got, and what is kept

`app/src/app/picture_shelf.rs`.

- A picture of a message, an answer or a step is asked for when its row comes onto the screen (`media::in_sight`), as a
  browser does with `loading="lazy"`; what is got is the file, or a smaller copy of it (below). One that nobody comes near is
  never got, and side chats look only at what is on the screen. An answer with several gets them together, where a
  browser goes by each picture.
- A row says that it is on the screen only once it was drawn: 0.1 s after the thread is here, 0.2 to 0.6 s on a computer
  that is busy. So a thread that opens at its end asks for the pictures of its last rows as it comes
  (`get_pictures_at_end`, three at most), as far up as the guessed heights of the rows (`thread::estimate`) say that they
  are sure to show. Not above a page or a card whose height nobody knows, not where it opens somewhere else (where it was
  left, at the last message, at a search's find), and not in a pane that has shown no conversation yet. The answer to
  `assets.createUrl` seldom waits behind the thread's data: at 62 ms there and back it took 0.07 to 0.08 s in nearly all
  runs, and 0.31 s once, with four apps on one core.
- What is got ahead goes by whose line it is (`viewer/ahead.rs`), by the rows of the thread, because the list makes its
  rows half a window ahead only. The web app's list makes them 250 to 375 points ahead, and its pictures with them.
- From a server on this computer (the way in use is `Kind::Loopback`): the eight nearest above and below, two at a
  time, while none that is seen is on its way.
- From any other one: once those on the screen are here, those within 250 points above and below it
  (`viewer::when_near`, a second observer with a margin), so that a first move from rest shows no empty box, and nothing
  further while the thread is only looked at. Pictures only: a video or a sound of an answer is got once it is seen.
  T3 Code's list draws 250 points beyond (`drawDistance`), split by the way it was last scrolled, 375 and 125; here it
  is 250 on both sides. A scroll by hand gets the next one on the side it goes to, two when it is faster than two
  screens a second, while none that is seen is on its way, and nothing more 250 ms after it stops. Of those that come
  onto the screen three are on their way at a time; the next waits and is asked for only if its row is still on the
  screen when there is room. So a flick asks for few of those it passes.
- What waits is found again by the rows of the conversation, so only what the conversation asks for ever waits
  (`holds_back`). What a side chat, a subagent, an opened step or the viewer asks for does not, also where the
  conversation has the same picture: a fork shows what its thread has, under the same key.
- What an opened step shows gets no margin: it is got when it is seen.
- A LAN address counts as another computer here on purpose, unlike in the check for a silent server: a VPN gives the
  same addresses over any line, and on a real home network a picture asked for late costs a few milliseconds.
- The files stay in memory for all panes of a server, 96 MB of them; the pixels go with the thread. So a thread that is
  opened again asks for none of its attachments. A file of the host is shown as it was last, and got again only when
  `fileRevision` is another one. Nothing of this is on the disk: after a start of the app all are got once.

### Smaller copies

`app/src/app/viewer/sized.rs`; the server's side is `crates/talia-web/src/copies.rs`.

- From a server on another computer the pictures of sent messages, of answers and of files that a step looked at are asked
  for with `fit`, talia's own field beside `resource` in `assets.createUrl`: 1200 by 768 pixels for a sent one (what the
  app made of the file anyway), and for the others 480 points times the pixels to a point, 960 at least. An older server
  and T3 Code's drop the field and send the file, and all is as before.
- Whether a copy came shows in its size: the answer to `assets.createUrl` says how large the file's picture is. Everything
  that goes by a picture's size (its shape in the conversation, a picture among words) goes by that one.
- Not over a line that answers within 10 ms (`InUse::quick`, from any answer of the connection: none is here sooner than the
  line lets it): there a file of 1 MB is here before a copy of it is made. Twenty slower answers one after the other take
  that back, because a socket can live on while the computer goes elsewhere. A file that was got so is shown over a slower
  line too.
- The viewer, "Save image", "Copy image" and "Add to chat" get the file. Until it is there the viewer shows the small one,
  as large as the file will be. If the machine is not reached it stays, with words that say so and "Try again"; when the
  connection is back it is got by itself, also when the refusal comes only then (a line that died silently is given up after
  15 s): it is asked for once more. "Moved or deleted" is said only when the server said no. The pictures beside
  the opened one are got once that is there.
- "Copy image" of a copy is a row of the app's own menu. A file that is here within two seconds goes to the clipboard; one
  that takes longer is offered with a button, because by then the person may have copied something else. What is
  copied by selecting words or in another program cannot be seen from here, so within the two seconds it would be replaced.
- A whole file of an answer's or a step's picture is unpacked with no more pixels than it is drawn with either (`Main::answer_image`;
  480 points a side, two pixels to a point at least): of 2,880 by 1,800 that is 3 MB instead of 28. Rune keeps 96 MB of unpacked
  pictures on the graphics card (`DEFAULT_MAX_RESIDENT_BYTES`; no app can set it), and one that was thrown out is empty for a frame or more
  when it comes back. For a sharper screen it is unpacked again from the file, which `Seen::whole` holds (the shelf has the same one), and
  "Copy image" takes that file. What moves, and drawings, are as before.
- A window that goes to a screen with more pixels, or is enlarged, gets the pictures of answers again that are too coarse
  for it, also those that were on their way; the coarse ones stay until then. Never for fewer pixels. At more than four pixels
  to a point the files are asked for.
- The server drops what upstream's schema does not have, so `fit` is named in `keep_added` (`talia-server`'s `methods.rs`).
- Not so: a server on this computer (its files take nobody's line), the pictures in the output of a tool, videos.

## Pictures that move, and formats

`app/src/app/moving.rs`; Rune's features `animated`, `avif`, `bmp` and `icc`.

- GIF, animated WebP and animated PNG play in a message, an answer, a file's page, the viewer, a pull request and
  over the message field (its tile). A still copy is shown first; the frames take its place once a thread of
  their own has read them.
- Only what is painted asks for its next frame, so one that is scrolled away, in a hidden tab or behind another page
  costs no processor time. All stand still under reduced motion, while the window is covered or minimised, and under
  the settings and the usage page. (The web app plays them under reduced motion too.) Once reduced motion is switched
  off they go on with the next thing that draws the window.
- Up to 4 MiB of frames are kept whole; of a longer one the first frame, the file, two more frames and the canvas they
  are drawn on. One of more than 4 million dots stands still (2560 x 1440 plays): Rune keeps at most 64 MiB of
  canvases, eight bytes a dot, and reads neither to its end when two in view need more. The same can still happen
  to three of 2560 x 1440 or five of 1920 x 1080 that are seen at once.
- One that comes back into the message field because it could not be sent stands still in its tile.
- Measured on GitHub's Mac with a GIF of 800 x 600 dots, 20 frames a second, 20 s, 6.2 MB: 28 % of a core in the
  tile, 46 % in the viewer (the tile plays on beside it), nothing under the settings or minimised; 110 MB before
  it, 193 MB at the end. That Mac has reduced motion switched on: `accessibilityDisplayShouldReduceMotion`.
- The clipboard gets the first frame.
- BMP is drawn. AVIF: a Mac's system reads it; on Linux an installed `libdav1d` or `libheif`, otherwise the picture is
  shown as one that cannot be read. An AVIF that moves is not read. Colour profiles in the file are followed.
- Not drawn, where the web app has a decoder of its own: HEIC and TIFF. Rune's `heif` wants a library that a Mac does
  not come with, and it has no TIFF.

## A newer version of this app

`client/src/releases.rs` reads the list of releases, `app/src/app/releases.rs` says when and what was found,
`app/src/release_view.rs` draws it. Scenes `release` and `release-about*`.

- Only a build with `TALIA_RELEASE_VERSION` asks: 15 s after its start, then every ten minutes, a failed look once more after
  two minutes. The web app's desktop shell looks hourly. A look that is over its time is done when the window is seen
  again, and usually 15 s after the computer woke up, when the network is there (at once where something else of the system is heard first). The request carries `user-agent: talia` and nothing else of anybody.
- GitHub answers 60 requests an hour to one address without a sign-in. An answer of "not changed" counts too (tried on December 26, 2026),
  so no `ETag` is sent. After a refusal for too many it waits as long as GitHub says, at most an hour by GitHub's clock
  (`x-ratelimit-reset`) or a day (`retry-after`), and says nothing; only a press says why. A look that finds nothing new draws nothing.
- Drafts and releases without this computer's app (`talia-mac-app-arm64.zip`, `talia-desktop-linux-x64.tar.gz`) do
  not count; a version with a suffix is offered only to a build that has one. The page opened is made from the
  checked version, never taken from the answer.
- The sign at the sidebar's foot opens the notice (the web app's "manual update" one, with the release's notes);
  "Dismiss" keeps the version in `dismissed-release` of the app's folder. The About page has "Version" with
  "Check for Updates" and keeps saying that a newer one is there.
- "Check for Updates…" in the Mac's menu bar (only with a release version, off without a server) opens the About page
  and looks at once. After a look that failed, and with no newer version to tell of, the sidebar's foot has a button
  that looks again, as the web app's desktop shell does.
- This notice is for a copy that the app cannot replace; the others update themselves (next section). There is no update
  track to choose: nightlies are offered to nightlies alone.
- Not as the web app: what was found stays told after a later look fails. Never tried against a real release: there is
  none.

## The app updates itself (row 34)

`client/src/updater/` does the work and is where the safety is; its head says the order of the checks.
`app/src/app/updater.rs` says when, `app/src/updater_view.rs` draws it, `app/src/main.rs` has the two starts that are no
app (`--release-version`, `--finish-update`). Scenes `release-fetched`, `release-question*`.

| File | What it decides |
| --- | --- |
| `states.rs` | upstream's states, steps and words; compared with upstream's own code (`tests/upstream/updater.mjs`) |
| `attempts.rs` | fetched unasked once, once more a day later, then only by a press |
| `fetch.rs` | HTTPS and GitHub's servers only, also after a redirect; one line of SHA256SUMS; size limits |
| `unpack.rs` | files and folders only, inside the target; the seal, a digest of all that was unpacked |
| `signature.rs` | on a Mac: team, bundle id, notarized, and the version under the signature |
| `place.rs` | whose folder it is; one updater at a time; the swap of two names in one step |
| `swap.rs` | the watcher, the notes on the disk, going back |
| `pair.rs` | on Linux: the server beside the app, whether it is the app's, and which of two versions lies there |

- What a look finds is fetched and checked by itself. Nothing is installed before "Restart to update" in the question,
  which says how many threads are interrupted: those of the server that ends with the app. Others go on.
- Beside the app lies `.<name>.update` (0700): `download` and `next/`. After the swap the version before lies in `next/` until
  the new one has shown its window, and is deleted then. No version is kept to go back to by hand.
- The restart: the app starts itself once more as the watcher and quits as at any quit (drafts written, unsaved files
  asked about, its server stopped). A quit that is answered with no ends the watcher. The watcher waits for the end of
  the app, checks everything again, swaps, starts the new version and waits a minute at most for its window. The new
  version reports two seconds after its first frame, when the window still answers. If it does not, the watcher ends it,
  swaps back and starts the version before, which says so once. That version is offered again, but not fetched unasked,
  and the About page and the message lead to its page as well.
- **A start by the person meanwhile** must not become the running app: the new version would hand over to it and end, and
  files would be swapped under a running program. So the app hands its watcher a locked file (`watched`) as its output,
  which the system frees when the watcher ends. A start that finds no app running and this file locked waits (three minutes
  at most) and then becomes, by `exec`, the version under the app's name. What the watcher starts has the first argument
  `--started-by-update` and does not wait.
- **One icon in a Mac's Dock.** An app that starts while another of the same bundle is still counted gets an icon of its own, and
  the kept one stays without its dot; it outlives later updates. So on a Mac the start by the person ends at once and a plain
  process of the program waits in its place (`swap::wait_apart`, `TALIA_WAITS_FOR_UPDATE`). It never becomes the app: it hands over
  to the one that runs or has macOS open one, so that window, dot and permissions are talia's; only when `open` fails does it
  go on itself. It ends when the console is not this user's (a sign-out, or another user in front). The watcher starts a version only
  when `lsappinfo` had no talia, and no start made way (`pressed`), for a second: the Dock hears later that one has ended (a
  second icon at 0.4 s on macOS 26). It uses `open` without `-n`: a press in the last moment is then taken for the app, ends and
  leaves its mark, and the version is started again. Each press makes the mark longer, and only that it changed since the look
  before the start counts: a file's time may lie behind the clock. Where another app stays for five seconds, or that happened three
  times, it starts beside it all the same. What it starts last, after a refusal or the way back, it stays for until that app
  holds `running.lock` (15 s at most). In a Mac's terminal a start during an update answers 0 at once, whatever comes of it.
  Tried on macOS 15, 26 and 27: the first press on the
  icon during an update made a second one each time (four Macs of four); stand-ins started right after the quit 17 of 90, once gone 0 of 90.
  `mac-update-trial` presses the icon, in an update and in one that is undone, and counts. A link opened in those seconds is not handed on.
- A new version that **ends well** without having shown its window (it handed over to an app from another place, or was quit
  within two seconds) is undecided: nothing is swapped back or noted, and its next two starts decide. On a Mac `open -W`
  succeeds after a crash too, so there the app leaves a file `left` to say that it ended well.
- When the watcher itself is gone (a power cut), the next start goes on from the notes: a new version has two starts
  without a window, then the version before is put back and started in its place.
- **Data and going back.** The app's own files are JSON. Drafts and sign-ins of a shape that the version before does not
  know stay on the disk or are set aside; settings and the copies for reading offline count as not there. So far no
  version has changed a shape. The database is the server's. On a Mac the server is in the app, so a new version starts its
  server only after it has reported that it runs: before that nothing has touched the database, afterwards nothing goes
  back by itself. Who goes back by hand after that needs the older database too ("How to go back" in docs/running.md).
- **On Linux the server is a second file**, `talia` beside `talia-desktop`, in a folder that may hold anything of the
  person's. No system swaps two files in one step, so `trying.json` gets the digests of both servers first; then the server is
  swapped, and the app last. Going back it is the app first and then the server. So there is one state between the two, old app and
  new server, whichever way it was going, and whoever starts the app then starts the old one, which puts its own server
  back before it makes a window (`swap::starting`). Which server lies there is told by its digest, never by how far somebody
  thinks it came; a disk that kept the two steps in the other order is put right the same way.
  | cut off or failed | what lies there | the next start |
  | --- | --- | --- |
  | before the note, or after it | old, old | the old one, which says the update was cut off |
  | after the server's swap | old app, new server | the old one puts its server back |
  | after the app's swap, until the window was shown | new, new | the new one; two starts without a window put both back |
  | going back, after the app's swap | old app, new server | the old one puts its server back |
  | the swap back fails too (the disk turned read-only) | old app, new server | the app runs, says why, and starts no server; each later start tries again |
- **Once a version has shown its window it never goes back**, whatever is wrong with the files: its server may have taken up the
  data. So the watcher looks once more after it has ended a version that showed nothing for a minute; when the window came in that
  moment the version stays and is started again. The two marks are removed and the folder synced before the server starts (`swap::runs`).
  Where that fails, the version starts no server and says so, with the folder's name; the watcher puts the version before back within
  the minute, or the next start does, because the mark of a second start cannot be written there either. If only the sync failed, the
  marks are gone, and the next start is the same version with its server. This is the Mac's way too.
- What that cannot do: a person or a service that starts `talia` itself between the cut and the next start of the app gets the new
  server, and that may change the data. The same holds while a new version has not shown its window yet. While that server runs
  its file stays (`World::is_somebodys`): the app that comes back has no server beside it that is its own, starts none and says
  so, and its first start after that server has ended puts it back. A server that an app started which is gone does not count: it runs
  on, and the next app takes it over.
- **Whose server it is** (`pair::server`): a program of its own beside the app. Not a link (the terminal's command), not a script (the
  launcher of `talia install`), and not a server's own download, known by `web/` beside it, which has `talia update`. An app
  with none of its own **gets none**: which server it uses was the person's choice, and one that appears beside it would be
  started from then on in place of an installed one. The README and licences beside the app follow when the README
  there is that of the app's own download and of the version before. `VERSION` goes first (`swap::runs`): the new app
  starts its server at once, which reads that file at its start and would name the version before until the next one.
- Refused before anything is touched: an archive without a server for an app that has one, a server that does not run here or that
  could not read the data of the one before (`service last-migration`), a `talia` that does not answer as talia's server,
  one that cannot be read, and one from which a server runs that this app did not start (`Failure::Served`, by
  `/proc/<pid>/exe`): without its file it could not start its helpers any more. Every process of the file counts as a server but for
  the commands and helpers in `pair::COMMANDS`, since `talia <folder>` is one too; a test reads those out of the server's code. It is asked at the press, where the app then goes on, and again by the watcher.
- A copy that cannot be replaced keeps the notice with "Open downloads". The disk is tried for it too, with two small files
  in the update's folder.
- `TALIA_DISABLE_AUTO_UPDATE=1` (upstream's `T3CODE_DISABLE_AUTO_UPDATE`): nothing is looked for or told.
- **What SHA256SUMS protects against on Linux**: a broken, cut or mixed-up download, and a mirror or cache that hands out
  another file than the release has. **What not**: it comes from the same release over the same connection, so who can
  change the release, or the account it is made with, changes both. There is no signature that would tell; on a Mac there is.
- `scripts/linux-update-trial` (`linux-update-trial.yml`, by a push to `ci-linux-update/<name>`) updates the archive as a release has
  it, out of a folder of versions under Xvfb: forward, back, with the app's swap failing, with the watcher killed between the two (both
  by `strace`), under somebody else's server, and the app alone. Like the Mac's it begins with a rehearsal, goes on with 0.2.0 and 0.2.1, and
  offers 0.2.0 a whole rehearsal with a higher number, which has to stay where it is.
- `scripts/update-end-to-end` runs it with two real builds, a release server on this machine and Xvfb, while a person who
  cannot wait starts the app again and again.
- Every later version has to keep `--release-version`, with which an update is asked before it is installed, and
  `--started-by-update`.

Missing or not tried:

- The Linux pair on a real desktop, on Wayland, and with a real loss of power.
- **No Mac build has updated itself yet**: `TEAM` in `client/src/store.rs` names the team since Dec 23, but no signed app was
  made so far. The Mac's way was never run with one; its decisions are tested with stand-ins for `codesign`, `spctl` and `plutil`.
- Upstream's managed policy for updates (`DesktopUpdatePolicy.ts`): talia's server has none.
- On a Mac whose displays sleep the first frame may not count as shown. A good version would then be ended after 60 s and
  the one before come back. To be tried on a Mac before `TEAM` is set.
- A desktop that ends the app's whole cgroup when the app quits would end the watcher too. The next
  start by the person decides then: before the swap it is still the old version, after it the new one has its two starts.
  Nothing starts the app by itself in that case. Not seen anywhere yet, and not tried.
- A new version that is quit within two seconds at both of its first two starts goes back at the third.
- If the screen shows no frame of the new version within a minute (a locked Wayland session may not), it counts as not
  starting and the version before comes back.

### Out of a folder on this computer

`client/src/updater/versions.rs` (which folder, what is newest there, the copy, what a version needs),
`app/src/app/updater/versions.rs` (when it is looked, what is said, waiting). The layout is in the first file's head;
`native/scripts/put-version` writes it and `put-version-test` tries that with stand-ins for Apple's programs. It refuses a line of more than 300 characters, which the app would cut off.

- It is the second `Source` of `fetch.rs`: only the bytes come from elsewhere. The archive is copied into the updater's own
  folder and its sum taken there; everything after that is the way of a download, up to the watcher. Folder and files have to be
  the user's own, writable by nobody else, and no links. The later of GitHub's newest and the folder's is offered.
- What lies ready is asked with `--release-version` what it needs. It answers `talia-needs protocol <n>` on stderr (stdout is
  compared whole by the versions before). Another protocol than a connected server's, or a server in the app whose
  `service last-migration` differs from the one that runs, is refused aloud (`Needs::refusal`). A server that is not connected
  at that moment is not known, so nothing is said of it.
- One press restarts at once when no agent stops by it; else the question is asked, with "When they are done".
- **A restart that begins by itself** (`App::restart_when_free`, `Stands`) counts down five seconds, as upstream, with "Restart now" and
  "Later" in the window of the arrow, or in a message while that is closed. The mouse and the keyboard do not stop it. Whatever does is
  said there, on the arrow and on the About page: agents (how many), nobody there, dictation, something on the screen that is kept nowhere
  (`Main::only_on_screen`, which names it, also behind the window), an open dialog, a field other than a message's, a page
  without the window (adding a server, the welcome). Menus, searches and the window of the updates hold nothing.
  When the wait begins, the messages that the version is there ("is ready", "Update downloaded") go: one about an update is enough.
  Anything that comes between begins the countdown anew, which is also the pause that an agent between two turns needs.
- It waited for a pause of 5 to 50 seconds before, and said nothing: whoever watched it and moved the mouse kept it waiting for ever.
- A message's words need no wait: every quit writes the drafts down first.
- "Nobody there" (`presence.rs`) stays: the screen is locked, or the computer was not touched for 50 seconds (`rune::system_idle_time`; displays
  sleep after a minute at the earliest). Behind such a screen a good version would count as one that does not start, see below.
- **What the person agreed to** is the runs of agents that worked at the press (`Works`: server, thread, when the run was asked for). It lasts
  as long as the restart does, also when they leave. It used to end when they left, because it was for every agent, also those that
  began since; now one that begins later, or the same thread's next run, is waited for in any case.
  A quit that first asked about files or words looks at the agents once more before it goes (`App::stays_for_agents`).
- Not seen: what is typed into a page of the in-app browser, and a comment on such a page once its marking ended (it is kept in memory
  only). Every quit loses both.
- **What a quit used to lose** and is kept now, for every quit: half an answer to an agent's question (also in a side chat; it goes to
  the message when the question went meanwhile), and what is still being dictated (it is written down first; when that
  fails the app stays). Still lost: the title or description of a pull request that is being rewritten.
  A pairing, a removal or a saved address that still waits for the Keychain, or for another running app that holds the lock, is
  waited for (two seconds at most, `App::finish_keeping`), and so are, with each server's copy (half a second), the order of the
  addresses and taking away an address that was paired directly. One that cannot go in that time is back at the next start.
  The copies queue behind such a removal: while another running app holds the lock, they are written later.
- A version that ends at once: the one before is back within a second on Linux, tried by hand; on GitHub's Mac 16 seconds after
  the broken version was put there, which counts the look, the fetch and the checks too. One that hangs without a window: after a minute
  (`swap::PATIENCE`), in which there is no app.
- Behind a locked or sleeping screen a Mac should give a window no frame (not tried on one), so there a good version goes back too. When nobody touched the
  computer in that minute (`rune::system_idle_time`), the sentence is `Failure::Unseen`, which names that and does not say that the
  version does not start. The watcher is the program of the version that is left, so the words are those of that one. On Linux the
  first question for the idle time has no answer yet, and there the old words stay. "Restart now" can still run into it when the person locks the screen in that minute.
- **The signature on a Mac.** The app asks its own bundle with `codesign --verify --deep --strict` before it takes any update, and is
  silent when that fails: then there is no arrow. `scripts/mac-app` once signed the server before Info.plist was written, which
  `--strict` alone does not see and `--deep` refuses; now every script asks with `--deep`.
- **What the trial on GitHub's Mac has shown** (Dec 24, macOS 15.8, `/Applications`): forward twice, back from a version that ends at once, the
  thread and the half-typed message kept, the server untouched; refused: a wrong sum, half a zip, a changed bundle, none signed. macOS asked nothing about App Management. Not shown there: talia's real signature, a press by hand, a locked screen.
- **How it is tried.** Linux: `scripts/update-end-to-end`. A Mac: `scripts/mac-update-trial`, only on GitHub's
  (a push to `ci-update/<name>`, `update-trial.yml`): `/Applications`, forward, back, and everything that has to be refused. Its
  app is compiled with `TALIA_TRIAL_SIGNATURES` (`signature::TRIAL`), takes any signature that is whole, and presses the
  arrow itself; nothing turns that on in a program that was compiled without it. talia's real signature is asked by
  `scripts/check-version <zip>` on any Mac, through the version's own `--check-version`; a trial's build answers no.

### The arrow and its window: update everything

`app/src/app/everything.rs` (the plan, the run, what the arrow shows), `everything_view.rs`, scenes `updates-window*`,
`app/tests/it/everything.rs`. Upstream: `updateEverything.logic.ts`, `useUpdateEverything.ts`, `UpdateEverythingDialog.tsx`.

- The arrow is there while something can be updated, is being updated, or failed. A press starts nothing: it opens the window
  and asks every connected machine to look again (`server.refreshProviders`, said for a minute at most).
- The window has a row for each machine with what it gets (this app, its server, its agents' programs), what its restart ends
  and what it waits for. "Update" does the machines side by side; on each the agents' programs go before the server. This app is
  last, because it restarts. "When they are done" starts all of it once no agent has worked for five seconds.
  This app's own restart then counts down, as above. Agents are interrupted only when the window said so of
  that machine and the person pressed "Update".
  Everywhere else a restart waits ("Waits for its agents…"): after "When they are done", after "Retry", and for a machine where
  no agent worked at the press. Where this app's own server does not say who works, the person is asked.
- **Every server of talia goes to one release**: the one this app gets by the same press, else its own (`App::aim_servers`, each
  tick; `updates::offer` with a `goal`). The server's `serverVersion` stays upstream's through many releases, so
  `capabilities.serverInstallation` is read: `release`, and `updatesTo` or `cannotUpdate` with why. Servers from
  before `with_installation` (talia-service.md) say it only at `/.well-known/t3/environment`, which every connection reads first: it is put into their
  configuration and `ready` where they leave it out (`updates::complete`). The press names the release and
  the server fetches it then. What already waits there and is as new or newer is taken instead. A server from before
  those fields that has nothing waiting is told of in words only: its release is not known, and it refuses a version it does not
  have. A build from source has no goal, and this app's own server never has one.
- **The goal is fixed at the press** (`Run::goal`): while a run is open a look for newer versions changes nothing, and what one found
  is taken up after it (`App::looks_after_the_run`).
- What cannot be updated is behind "N skipped", which is open by itself while the person has something to do there (`talia update`
  on that machine, a page), and is shown after the run too, which then says "Everything else is updated". Why: not connected (offered when it is back), no permission, a manual update,
  the server's own reason, a server that is updating already. With nothing else to do there is no arrow; the About page has the command to copy.
- A run presses what the pages press (`Main::update_all_providers`, `start_server_update`), so there is one
  way for each update. Closing the window stops nothing. A failure keeps the run with "Retry" and "Dismiss". One that failed is done
  as soon as its machine is up to date, whoever did that (`App::settle`); what "Retry" cannot try stays, with why. A server that
  answers that it is at an update already is followed to that one's end (`Accepted::joined`): no id is known, so its release ends it, or a `ready` with a new `at`. A server of talia that
  does not say its `release` ends it only so: its `0.1.17` compares as newer than every release.
- **This app is a line of the run** (`OwnStep`), and why it failed stays there. It waits for each server to take its update on, not for the end
  of it, as upstream. Then it counts down and restarts, as above. After a failure it does not restart by
  itself (`Own::Asks`), also when the failure comes while it is about to: the window has "Restart to update". During a run the machines have no messages of their own (upstream's `quiet`);
  when nothing of it goes on any more and the window is closed, one message says how all of it went. "Later" and "Dismiss" leave the version ready, and the arrow offers it.
- **What is left of a run is in `update-run.json`** (`updates/kept.rs`: names, reasons, ids; no token), written whenever it
  changes, so that it outlives the replacement, a quit and a crash. The next start reads it once the list of machines was read
  (`App::resume`, not `App::found`, which comes before the first frame), says in one message how it went, and the arrow and the window go
  on with it. Each server is followed by the id of its update, also one that had only said that it is at it, for what is left of the 32
  minutes. What had not reached its server is not pressed again: it failed, and there is "Retry". An app that was
  put off, or was closed before it was replaced, is remembered (`Run::behind`): the message then says that it is not updated yet, since a start does not
  know of the newer version for some moments.
- A server can say in `note` what it waits for ("Its files are being published…"). For `SHA256SUMS`, which GitHub does not
  have for a moment while files are added to a release, this app asks again for some seconds (`updater/fetch.rs`).
- The sidebar no longer says "Agent update available" and "Server update available". Its pill of running and finished updates
  and a server update begun on the About page stay.
- Not as in the web app: servers in the app are replaced with it and have no row of their own; this app does not
  restart by itself after a failure; the message after the restart stands beside the run in the arrow; a server is
  fetched after the agents' programs of its machine and not while they are updated; a thread's composer says nothing of its server's
  update, the sidebar does.
- **A server that this app started over SSH** (`Method::Ssh`, `app/ssh/replace.rs`) and that is too old to be asked: its machine is told over
  the connection ([native-ssh.md](native-ssh.md)). This app waits with its own restart until the machine has taken the update on; `Handed::ssh`
  has the next start ask that machine again. Its other servers over SSH are asked as every server is.
- Known and not repaired: a machine that goes away while its agents' installer runs leaves the run open until its answer is given up (30
  minutes), and this app's own update waits with it; "When they are done" is lost when the page that adds a server is open for five
  seconds, and by a quit; a server that was only downloading when this app was quit, and failed then, is said to have failed after 32 minutes at the latest.

## Settings: general, chat, threads and diffs (row 67)

- `client/src/preferences.rs` holds the web app's list of settings (`preferences/items.json`,
  recorded), the ids this app can find (`BUILT`), and the table of rows that draw themselves
  (`TABLE`); how a page takes part is said at its head. `app/src/preferences_view.rs` draws them
  and the search, `app/src/threads_page.rs` the new-thread rows.
- A setting of the server is changed there and holds in the web app. A client setting, which the
  web app keeps in the browser, is in `preferences.json` on this device and holds only here.
- Threads, Browser, Source control and Voice have the picker of a project
  (`app::preferences::SCOPED_PAGES`). For all servers it has the projects of every server that is
  there, copies of one repository on several of them once. A value that a project's `t3.json` gives
  is not shown as such.
- **All environments** (`client/everywhere.rs`, `app/everywhere.rs`; `scopedSettings.ts`): Threads,
  Browser, Source control, Voice, Labs, Keybindings, Devices, Worktrees and Maintenance
  (`everywhere::SHARED`) are about every connected server until one is picked in the head. Whatever
  saves a setting also calls `Main::share` with a `Change`, and `App::tend_everywhere` makes that
  change on the others, each payload from that server's own settings (a project's entry is replaced
  whole, a cleanup policy goes over the stored rules). A project's setting goes to the servers that
  have the project (`App::machines_with_that_of`), also from the project's own page. A new way to
  save a shared setting has to call `share`, with the project it is for.
- **The name, the icon, the pin and the archiving of a project** (`app/project_copies.rs`; `useProjectGroupUpdate.ts`)
  go to every machine that has it, from its page, the palette, the folders and the filter alike, and to none while one of
  them is away or (pin, archive) cannot keep it: that one is named. One that refuses is named and the others keep the
  change (upstream stops at the first). The page says before where a change goes, and afterwards where it is not the
  same. Unlike upstream a name and an icon go only to the same folder of the repository, one on each machine: another
  folder is a project with a name of its own. Pin and archive go to all that the lists show as one project; the archive
  row names the other folders, and only the copies it named when it was pressed are archived or taken back. A machine that was never reached has no list here, so nothing can be said of it.
- An archive is a mark (`archivedAt`) and deletes nothing. A project counts as archived when every copy is; where they
  differ the row has both buttons. Adding the folder of an archived project again brings it back on that machine alone,
  as upstream.
- **One icon for all copies** (`app/project_icons.rs`; the web app draws each with its own server's). Of the copies at the
  same folder of the repository, all are drawn with the icon of the newest file (`sourceChangedAt`, see
  [`talia-files.md`](talia-files.md)); a copy without a time is the oldest, and with no time at all each keeps its own.
  An icon that was chosen for a copy goes before those that were only found; with two different chosen ones each keeps
  its own, and the copies without one have the newest that was found. Where none of those has a time either, a copy with
  no icon at all has one of the chosen ones, picked by what they are (`Choice::rank`: a picture before a symbol) and not by
  machine or time, so it is the same at every start. A chosen picture (`Picked`) of the project's folder is known by its
  place there, one from outside it by the SHA-256 in the revision its server names (`v<sha256>-<name>`): the same file at
  another path on another machine is one choice, also for the project's page and "Use this icon everywhere". An
  archived copy lends its icon to none while another is there. This is only drawn (`Main::shown_icon`, which every
  place that draws an icon asks): nothing is changed on a server, and "Use this icon everywhere" gives the shown one.
  The time is kept on this device with the icon, so nothing changes while machines connect; therefore a large SVG is
  kept too, as a thumbnail.
- **A project's icon has one way to be drawn** (`project_setup_view/icon.rs`): by its server and its id, `on` with the server or
  `of` with that server's screen, never by its name. A list calls the copies of a repository by the repository
  (`owner/name`), which is no project's title, and only another machine may have the project. The archive alone may name one
  that no list has, which stands as its letters (`of_archived`). `tests/it/parts_only.rs` is red where another file makes a
  sign out of a name, or looks for something by its title in a file that draws these icons. The rows of a conversation are
  kept: `Main::follow_links` notes for each what its chips of threads are drawn with, and runs again when an icon changes.
- A picture as the icon is a path in the project's folder. A machine without that file has its automatic icon there
  (`ProjectFaviconResolver`) and is drawn with the file of another copy. One picked in this machine's own file dialog that is
  inside the folder is saved by its place in it.
- A picture from outside the folder (only from that dialog; upstream has no such choice with several machines) is a path
  of one disk. With one machine it stays that. With several the app reads it off its machine through the project's icon
  (the path is set there first, because a server gives no other file), uploads it to each and names the upload in the
  `project.update`; each server keeps it (`faviconUpload`, [`talia-projects.md`](talia-projects.md)). The capability is
  `projectIconUploads`: while a machine is away or lacks it, nothing is changed anywhere. A kept picture is known by its
  file name, the hash of what is in it, so the copies are known to have the same one. "Use this icon everywhere" does it
  for a picture that only one machine has.
- **The settings of a project** go to the same folder of the repository on each machine, not to the first of the group
  as upstream's: another folder is another project. The project's page names the machines that are not connected and so
  left out.
- **The actions of a project** (`app/action_copies.rs`; `useProjectScriptSettings.ts`) are commands, so where a change
  goes stands over the first field of the form (Return saves there, with the button out of sight), and only those
  machines get it, after the page's own has taken it. They are settled as the form or the list of imports opens: one that
  comes later, or was away in between, is named and gets nothing: nobody may have read words that changed. From the project's
  page a new or imported action goes to every machine that is there, a change or a deletion only to those with the same
  list, each made in the machine's own list; upstream hides lists that differ and says nothing of where it saves. The
  form at a thread changes one machine, as upstream, and says which. The way back to the actions of all projects stays
  on one machine too (upstream: all): what it brings is not to be seen here. As on one machine, a new action that runs
  by itself takes that from the one that did. An app that is quit before the page's own server has answered tells no
  other machine; the lists then differ. An action of `t3.json` is offered by the shown list alone, as upstream, so a
  machine that had it already gets it twice. Lists that differ can be made the same from the row that says so
  (`app/action_copies/same.rs`; not in upstream): always after a question, since the replaced list is gone. It shows the
  commands the other machines get and what each loses, and only a machine it names gets the list, while its own is still
  the one shown. The other way round is the same row on the other machine's page.
- **The default permissions** (`app/access_copies.rs`) are what agents may do without asking, so unlike the other
  settings, and unlike upstream, their row says which machines get what is picked, and names one that is away. The
  machines are settled as the page opens (`Opened`, also while another server stands in): one that comes later, or was
  away in between, is named and gets nothing until it is opened again. The machine that draws the page
  always takes what is changed, so where that one was left out before (another stood in for it), the row is closed:
  no control, and the words say that the page has to be opened again (`Main::access_closed`).
  A reset of a project goes only to machines where the same holds for all projects; elsewhere the project keeps its own
  and the machine is named, since what holds there was not shown and may be more. "Use this everywhere" gives a project
  the shown value, never the way back. "Agent browser access" and the device switches go everywhere as other settings.
- **For whom the pages are** (`app/settings_scope.rs`; `SettingsScopeContext.tsx`): the picked server
  and the project are remembered on the shown server's screen until the settings close, also past
  pages without a picker. A page about all is drawn from one server that stands for them: the shown
  one, or while that is away (or has not the chosen project) the first that is there. It goes back
  by itself, but never while something is typed or a dialog is open.
- A switch that is not the same everywhere stands in the middle and counts as off, so the first
  press turns it on everywhere (`preferences_view::switch_of`). Selects and texts show what the
  page's server has, with the note under them. The switches of a rule that deletes show
  the page's server's value and send its opposite to all, so that no press on one in the middle turns
  it on elsewhere (upstream the same).
- A project's cleanup rules have their rows only where its mode is the same on all servers, and a
  rule is refused by a server on which the project's mode is not "Custom": it would turn it on.
- Bindings, and the switches of Devices, are calls of their own (`SharedBinding`,
  `share_device_switch`). A **device host over SSH** (`app/device_settings_machines.rs`) is tried
  from every server the page is about, one that is away counting as failed; it is saved on each that
  is there, in that server's own list and under its own id, and removed where it is. The dialog
  closes when all have it. The page lists the hosts of all, with "only on …" where not all have one.
  Hosts that cannot be told apart in every list (the same id or destination, otherwise different)
  are a row for each server, changed there alone (`groupDeviceHosts`).
  Its other rows (how a source stands, tool versions, Expo and Simlock hosts) are those of the
  page's server, and it says so; upstream saves the last two everywhere.
- "Restore device defaults" puts the servers' settings back on every one that is there, or the
  picked one alone; the question names them. Only what the question listed is put back.
- Rules saved quickly one after the other: each server keeps the rules it was sent until it answers
  (`hold_upkeep`), so the second is made from the first.
- "Custom" for a project's cleanup starts on each server from the rules that hold for it there
  (`Change::OwnRules`), never from the shown server's: those could delete worktrees on another.
- Such a page may be drawn from a machine that is not on the window. Its text fields must be reached
  with `App::field`, and Voice's tests are ticked by `App::tick_page_machine`. That machine's own
  state is marked `alone` on every pass, whatever page it was left on.
- Source control says whose tools and accounts it shows: those are of one machine.
- Of Providers only "Advanced" is for all servers, whichever machine is picked; its rows say so.
  Upstream keeps those to one environment. Accounts, secrets, tools, name and icon and the tunnel
  change one server.
- A server that refuses a change, silently drops the key or has not the chosen model or account is
  named in a message; the others keep the change. One that is **not connected** is skipped without a
  word (but for the default permissions and on a project's page), as upstream, and nothing is sent later: the difference then stands at the row.
- A row whose value is not the same everywhere says where and what it is there, with "Use this
  everywhere" (upstream says "Mixed" and has no button). Of a project it compares what the project has of its own. While a
  change is under way nothing is compared, or every save would flash the line. A row that draws
  itself says it with `preferences_view::source` or `differs`, and its key is in `everywhere::ROWS`.
- A change the server refuses is said under the page's head, and a typed field shows again what
  holds.
- A typed value is sent when its field, page or server is left and at a quit. While the server is
  not reached it is lost, with the refusal said; the web app is the same (its command fails with
  "… is not connected." and nothing is kept).

Threads also has the snooze choices (`snooze_options.rs` in the client, `app/snooze_options.rs`,
`snooze_options_view.rs`; the list every snooze menu reads), "Clone into host folders" (the clone
path of "Add project" and of a looked-up repository, `places/clone_layout.rs`) and "Suggest next
prompt". A snooze row keeps its place while it is edited and is sorted when the focus leaves the
list. "Custom snooze" leads to the choices only for the shown server.

Providers has "Advanced" (`upkeep_view/providers.rs`): automatic updates of the agents' programs
and the health check's interval, which is the same value as in Maintenance's background dialog.
Each is dimmed until the server has said the session may change it (`providers:manage`,
`settings:write`). The web app's writer models are the pickers of "Text generators".

A setting is offered only when what it sets exists here. Missing, with whose row it is:

- General: navigation entries (52). The language (the app is English). Time format, "show usage consumed", confirmations of
  archiving and unpinning: no row, not built.
- Chat: rich text (51), image resizing, side chats' place (64), opening at your last message,
  tool calls in chat, screen reader announcements and window title (58).
- Threads: project defaults (73).
- Appearance but light/dark and word wrap: 55; thread details: 65.
- Providers: 72. Source control, all rows: 74. Secrets: 76.
  Worktree submodules, background activity, diagnostics, telemetry export: 77.
- Maintenance: agent feedback is not drawn, the server offers agents none (it could send it
  nowhere). The git fetch interval is in the dialog of background activity.
- Browser but the agents' access: profiles, defaults, recording, link target (the browser's own
  settings); Devices, the whole page; SnapShots: no row, not built.
- Labs: only workflows, MCP gateway, guest links and fast worktree checkout (where every server it
  would be set on is a Mac) have something here to switch.
- About: not drawn: update track (talia's releases have one track), mobile app,
  privacy policy (talia has no text of one).
- Connections: local and remote environments, load balancing (78).

## Settings, Layout and Diffs

- Layout is the pane layout page: where a terminal and the other surfaces open and at which size,
  drawn as a picture that is edited (`client/src/layout_template.rs`, whose edits are replayed
  from the web app's, `tests/upstream/layout-template.mjs`; `client/src/layout_prefs.rs`;
  `app/src/layout_editor_view.rs`, `app/src/app/layout_page.rs`). All of it is this device's.
  Not drawn: "When it doesn't fit" and the three-finger swipe, as there is nothing to scroll. The
  undo list is lost when the page is left, as in the web app.
- Diffs has "Open subagents, pull requests, and changes panels proactively"
  (`client/src/proactive.rs`, `app/src/app/proactive.rs`). What has been offered is remembered
  while the app runs; the web app keeps it in the browser, so after a restart here a link that
  was closed may open again once. Not ported: a pull request panel following the thread's link
  when that changes, which the web app does also with the switch off.

## Settings: About

- `app/about.rs`, `about_view.rs`, `client/{command_link,about_licenses}.rs`. The command is a link
  `~/.local/bin/talia` to the program the app uses. A link or file of something else is never
  touched; a link of an older installation is replaced. Only the running app has a computer to
  install on (`About::computer`): a test says its own. Not on Windows. The palette's "Install the talia
  command in your terminal" opens the page and presses nothing.
- No folder of a new Mac's `PATH` (`/etc/paths`) can be written to without a password, so the link is in
  `~/.local/bin` there too. No "Add to PATH" (it would write a shell's files): the row has the line to
  copy, as `talia install` says it, and for a shell it does not know only the folder. It is a condition ("if a new terminal does not find it") as an app that
  Finder starts has not the `PATH` of a terminal.
- An app on a disk image (a read-only disk below `/Volumes`) or translocated by macOS makes no link: its
  path ends with it. An update of the app puts the next one at the same path, so the link stays good;
  after a move the row says that the link leads nowhere, and Install puts it right. After a move of an app
  that also had another name than the download's, the link counts as something else's.
- The app's server has its data in `~/.talia` (`serve --service --base-dir`), where the command looks by
  itself: `talia connect` finds the running one by its lock, and a second `talia serve` ends with 78.
- The licences are `client/data/licenses.json.gz`, made by `native/scripts/licenses` from both lock
  files, Rune's notices and the server's compiled-in files. Run it after a dependency changes; a
  test fails on an entry whose version is in no lock file. The JavaScript libraries of the web app
  that a server serves are not in it (the web app's own page lists them).

## Settings: local environment

- `app/local_env.rs`, `this_app` in `access_extras_view.rs`, `client/local_env.rs`: the switch at the
  top of Environments, asked before it changes. The question goes when its page is left. Off is a mark on this device; the app then stops the
  server it started and starts none, also after a restart, and the pairing screen offers to turn it
  on. A server installed with `talia service` is not the app's and keeps running. Offered only where
  the app has a program of a server.

## Settings: this machine (Sharing & access)

- `app/access_extras.rs`, `access_extras_view.rs`: the icon (`environmentIcon`, null for the one the
  server found) and the preview tunnel (`enablePreviewTunnel`, open by default as upstream has it;
  only for a server that says `previewTunnelSetting`). A change of the tunnel that failed or whose
  answer was lost, and a connection that is away, show it as open until the server says how it is.
- "Require approval for new devices" (`requireConnectDeviceApproval`) is the last row, for a server
  that has the setting. After a change whose answer was lost it is drawn off, so that the next press
  turns it on.
- "Talia Connect" stands above it: `app/connect_switch.rs` (what is known of each server, which press
  is under way), `client/src/connect/switch.rs` (the row's words and what can be pressed),
  `connect/link.rs` (the work). See "Linking a machine" under the client library.
- "Hold webhooks while offline" stands under it (`Hold` in `switch.rs`), only with the tunnel on,
  somebody signed in, a link with this app's service, and a server that says the setting: an older
  one would answer yes and hold nothing. The server takes both of its Connect preferences at once, so
  the state is read anew right before, and "publish agent activity" goes back as it was. One change
  at a time, of either switch.
- "Local network access" (`connect/at_home.rs`) stands under that, with the tunnel on and a server that says
  `accountDevicesAtHome`. It is shown to somebody who is not signed in too, so that they see an open port and can shut it. The
  addresses are named there and not under "Reachable at", as no pairing link leads there (`access::is_account_only`). Where
  the state cannot be read, the addresses that the machine told as `accountOnly` say that the port is open, and it can be shut.
  "Network access" says that only this machine can connect when that is known (`PortAtHome`); else that it is not known.
- Such an address is a way over the account alone (`Found::account_only`): "Pair directly" is not offered there, and what an
  earlier pairing gave for it (`--lan`) is kept and not used, so that it does not stand before the account's own way.
  The mark counts while the account's way is there: after signing out only the server can say that it still is so.
  Over a session that is not the account's the server does not tell these addresses, so the known ones stay then.
- Not drawn, it is the hosted account service's: agent activity.

## Settings: pull request sharing

- On the page of machines, folded, with two machines or more. It lends one machine's access to a
  code host to another, so every machine is "Off" until chosen, and both ends need "Read PRs" for a
  read and "Read and act" for a write. Choices are in `pull-request-routing.json` of the app's
  store, tied to the machine's saved address, and read again for every call. Removing a machine
  forgets its choice. No token leaves its machine: the other one is asked over this app's own
  connection to it.
- The rules are `client/pull_sharing/route.rs` (the web app's `pullRequestRouting.ts`), checked
  against calls recorded from the web app's own code (`tests/upstream/pull_routing.mjs`).
  `app/pull_sharing.rs` holds back a screen's pull request calls while any machine is trusted.
  A write goes to one machine, and on to the next only when it was refused before it was sent.
- Trust is held against the address the machine's **screen** talks to, not the saved list's: pairing
  moves the screen first, and a save that fails leaves the list at the old address.
- A write leaves within 15 s of the press or not at all (`route::SEND_WITHIN`, and the screens that
  read first check it themselves): a question that waited through the computer's sleep must not send
  a merge hours later. Its probes are asked once.
- Not as the web: two calls at once each ask which account is signed in.

## Settings: Worktrees, Maintenance and Diagnostics (`upkeep`)

- Worktrees and Maintenance (`upkeep_view.rs`, `upkeep_view/background.rs`, `app/upkeep.rs`,
  `client/upkeep.rs`): the cleanup rules, "Delete now", the last run, place of worktrees, "Start
  from remote", submodules, branch names, the two "Updates" switches, background activity and its
  dialog, "Keep awake", the way to Diagnostics.
- A setting is shown as **last sent** (`upkeep_settings`), so a second press undoes the first and
  "Off" goes out while the age before it is on its way. A refusal takes it back; a broken connection
  says it may not be saved.
- The server cleans up **at once when a rule changes**, so turning a rule on can delete without a
  further question (as in the web app); a line above the rules says so. "Delete now" asks first (the
  web app does not), and asks again when the rules changed meanwhile. It waits while a change of
  the rules is not answered: the server may still go by the old ones.
- A field of days is saved when the focus leaves its **row** (`leave_age_row`), not its input: a
  half-typed "1" must not be saved on the way to the list. The list is outside the row for focus, so
  an open list of that row counts as inside. Other fields save when the input is left; the handler
  has to be on the input itself (`on_blur` before `build`), the box around it never has the focus.
  Unlike the web app, leaving the window does not save a field of days.
- A setting that a managed policy decides (`lockedSettings`, by the setting's path, or `worktreeCleanup`
  for the two age rules of a thread) is shown as locked, takes nothing and offers no way back. The
  server refuses the change either way; this is what the person sees.
- Diagnostics (`upkeep_view/diagnostics.rs`, `app/upkeep/diagnostics.rs`, `client/upkeep/{diagnostics,
  telemetry,export}.rs`): every section of the web page. Both INT and KILL ask first and name the
  process (the web asks only for KILL). While the page is open the app asks again every five seconds
  (`diagnostics_tick`, from the frame).
- `client/tests/upstream/diagnostics.mjs` records the web app's figures, names, folded trees and
  background-activity patches; the Rust is compared with them.
- The database notice (`upkeep_view/database.rs`, `app/upkeep/database.rs`,
  `client/upkeep/database.rs`): a database from before it shrank on its own, with a gibibyte or more
  that only a rewrite gives back. The rewrite asks first; without the right or the server's offer the
  command is there to copy. Unlike the web app it names only the machine shown (the web lists all
  connected ones), and says "talia" for the server. "Dismiss" is kept on the device.
- "Delete old tool calls" in the same section, where the server has the capability of that name: for the shown machine
  alone, named where there is more than one, also under "All environments". On asks first and says what goes and when;
  off does not. The words are short on purpose; when a pass runs and what else stays is in `talia-log.md`. Not under Labs, as
  upstream has it: there it would be for all machines, and away from the size of the database.
- One project (`SCOPED_PAGES` has Worktrees and Maintenance): the picker in the head, a project's
  cleanup as Inherit / Off / Custom (only for a server that says `projectWorktreeCleanup`), each
  rule written with the whole set as the web app does. A setting only all projects share says "Set
  for all projects" instead of its control. As in the web app, a project's Maintenance has no
  "Artifacts and logs", "Delete now", last run or database notice.
- One machine (`upkeep_view/picker.rs`, `App::open_settings_of`): with more than one, the head of
  Worktrees and Maintenance says "All environments" or the machine picked, that of Diagnostics the
  machine. Under "All environments" the rules are for all, and the line above them names every machine
  they delete on; the database stays the shown machine's, by name. A question that waits to be confirmed is dropped
  when the machine or the project changes, so it cannot delete somewhere else.
- **"Delete now" about all environments** (`app/upkeep/run.rs`) runs on every machine that can and may,
  as upstream does, also on one without a rule of its own (old undo snapshots go there). The question
  lists what goes on each by that machine's rules; a machine runs only if its rules are still those it
  was asked about. Each says by name how it went, on whichever server the window shows.
- Unlike the web app there is no level of one checkout.
- Missing: Inherit does not say which rules of the machine then hold (nor does the web app); a
  project's save that is lost with the connection says only the error; two machines of the same name
  are told apart only in the open list.
- Missing: the web's feedback row (talia sends no feedback). "Start from remote" is also still on
  the Threads page.
- Tried against a real server: the "unchanged" rule on a branch that was merged, and a worktree with
  an untracked file. "Pull request is merged" needs a forge and is not tried from this app. The
  Diagnostics page and a signal are tried only with made-up answers.

## Appearance: sizes, fonts, contrast, width (row 55, slice 1)

What was chosen is kept on the device under the web app's client setting keys
(`client/src/appearance.rs`), and applied in one place, `look.rs`:

- **Interface size** is the window's zoom (`cx.zoom`, size / 16), times the
  zoom of ⌘+ and ⌘−. The web app sets the root font size, and everything it
  measures in `rem` grows with it; so sizes written in points need no change.
- **Code and terminal sizes** are pixels in the web app, so they are divided by
  that zoom. They are `look.code_font` and `look.terminal_font`; the message
  field's font is in `look.field`. A new field one writes a prompt in is built
  with `&look.field`, code with `look.code_font`.
- **Interface and code families** fill Rune's sans and mono slots, so no text
  style names a family.
- **Width** is `look.column` (there is no `COLUMN` constant any more).
- **Contrast** moves words and lines in `Look::styled`, by the web app's own
  mixes.

"Restore device defaults" (General, and beside "Appearance mode") puts back
what was changed, after a question that names it (`client/src/restore.rs`: the
list, in the web app's order; `app/restore.rs`: applying it). It takes the
device's settings and, where a server is shown, the server's settings the web
button writes.

**Font smoothing** (`fontSmoothing`, Mac only, under Typography's Advanced) is
on unless switched off, as in the web app: Rune then draws text without the
Mac's own thickening.

**Black chrome** (`themeBlackChrome`, the "…" of the Light tile, the command
palette, the appearance cycle) is the light appearance with the window and the
sidebar in the dark look on black (`Look::chrome`, `App::chrome_dark`). The web
app's notch, the black tab cut into the pane, is in the tile's picture only.

**Style** (`surfaceStyle`, `style_view.rs`): the web app's six, chosen from
cards with sample buttons. `surface_style.rs` makes one `Finishes` from the
worn look (the recipes of `index.css`), which `Look::wear` puts on the cards,
the message field and its send button, the ready-made buttons, menus and
dialogs. "Standard" leaves the app as it is drawn. Rune's ready-made buttons
take a fill and shadows but no gradient, so a button's finish is inset shadows,
and the web app's gradient rims are a plain line. Filled red buttons keep their
look.

Missing: the previews under the fonts. The other rows of the web app's page
(motion, app icon and so on) are not of row 55.

### Themes

The web app keeps the chosen theme in the browser, so the desktop app cannot read
it: the built-in themes are chosen here by name, and one of the person's own
comes over as the file the web app exports ("Add theme": a file, chosen or
dropped, or its text pasted; several files at once are paired and told apart as
the web app does it).

- `client/src/themes/` reads colours, theme files, the two-colour "vivid" theme
  and one changed colour as `themeColors.ts` and `themeFile.ts` do; the built-in
  themes are generated from the web app's source
  (`tests/upstream/themes.mjs`, which also writes the expected answers).
- A file is bounded (256 KiB, 100 files and themes, names of 48, the nesting
  `serde_json` follows) and checked; only a plain file is read, and nothing it
  names is followed. `collection`, `css` and `syntax` are kept, and exported
  again; `css` is not yet used.
- Code is coloured as the web app's two palettes have it
  (`client/src/code_colours.rs`, recorded by `tests/upstream/code_colours.mjs`),
  and a theme's `syntax` takes the whole palette's place, in code blocks, the
  diffs, the file pane and the editors (`app/src/code_colours.rs` puts them on
  the look). Rune tells 17 kinds of token apart, so a theme's finer names fall
  to their kind; it has no italics, a Markdown code block no bold, and code no
  kind names is the theme's `foreground` only in such a block. The theme editor's
  preview shows the code colours of the theme that is edited.
- The choice is per appearance (`themeLight`, `themeDark`), so a theme of one
  appearance takes that one only. `look.rs` maps the theme's roles to the look
  as the web app's sheet maps them to its variables.
- The editor lies over the window and the app wears the draft at once. It is
  opened by "New theme", "Edit" and `themeEditor.toggle`; `theme.select` opens
  the palette's list of themes.
- The settings are a modal dialog, and what floats over a modal without being
  one cannot be pressed or typed in. So the editor is a modal of its own.
- `rune::Color` is linear light. Numbers in sRGB (a theme's) go in through
  `Color::srgba_u8`, and what the web app mixes in sRGB is encoded first.

VS Code theme files (`themes/vscode.rs`, `vscodeThemeImport.ts`) are taken by
"Add theme" too; `include` is not followed for a file picked by hand, as the web
app does not.

"Search community themes" (`themes/open_vsx/`) asks open-vsx.org from the device,
as the web app asks from the page: up to eight openly licensed extensions, the
package checked against its SHA-256 and the ZIP limits, read in memory only.
`include` and `.tmTheme` files of a package are read. An installed package is
replaced as a whole, after a question. An import ends after two minutes (the web
app waits on) and when its dialog closes. The registry's name, publisher and
description are one line of at most 100, 100 and 300 letters, without control and
direction characters; "Source" says its host in its hover text. The library of
themes is parsed once for each change of it (`themes::reads` counts it for a test).
`tests/upstream/open_vsx.mjs` records the web app's own answers. No test asks the
real registry.

A theme whose `menu.background` or list backgrounds are as light as its text stays
unreadable on menus and chosen rows: the web app takes those colours the same way
and writes on them with the theme's text colour, so this is left as it is there.

**What shows a control** on a theme from elsewhere has a smallest contrast on each of the theme's
surfaces (`themes::seen`): an empty box and the track of a switch that is off 1.35 (`BOX`), the edge of
a field, a button with an outline and a card that is not chosen 1.18 (`EDGE`), which is what the app has
without a theme. A file may name only its ground, and what it leaves out is T3 Chat's: there the line has
1.04 on the raised surface. The web app is spared that, as it draws these rims in see-through black or
white whatever the theme (`--well-rim`). Only the lightness moves, and no more than it takes; a colour that
can be seen stays as written. Lines that divide are not touched: `Paint::line` divides, `Paint::edge` goes
around a control. The themes the app ships, and exact copies of them, stay as they are
(`themes::is_shipped`), T3 Chat's dark one too, which has the same faint line.

#### How a theme looks before it is chosen

- The tiles of "Appearance mode" are the web app's pictures of a window
  (`ThemeWireframe.tsx`), in its own colours whatever theme is worn.
- A card of the list shows one circle per appearance (`themePreview.ts`'s
  spots; `client/src/theme_preview.rs`, checked against
  `tests/upstream/theme_preview.mjs`). A circle is a button that chooses the
  theme for that appearance alone. The own look's card turns to "T3 Code
  Classic" and back (`setThemeVariant`), which is no card of its own any more.
- The palette's list of themes has the small circles; "Add theme" shows the
  swatches of the field's theme. All of it stands still.
- The themes of one package share a card (`theme_collections.rs`): pointing at a
  circle, or reaching it with the keyboard, fans out that appearance's variants,
  and "Remove" asks which of them go. The fan appears at once, without the web
  app's spring. Left out: the 3 point blur of a circle (the spots are soft as
  they are).

#### "HTML preview width" and "Panel animations"

- A page in a conversation may be wider than its messages, which stay where they
  are (`preview_lane`, compared with `chatCanvasLayout.ts`). Not while a browser
  or device floats over the conversation; an MCP app's row is never widened.
- The sidebar, the details column and the panes open and close on an ease-out
  of the chosen length, at once at zero and where the system asks for less
  movement. Zero is the default, as in the released T3 Code; the redesigned web
  app has 150 ms. Who never chose a time had 150 ms before and has none now, and so has
  who chose 150 ms: a choice that is the default was never kept, so the two
  cannot be told apart. It is a choice of this device, and no server has it.
  `Main::move_panels` is called where the sidebar or the column changes. For
  the panes `tabs_view::focus` asks for the time (`Main::move_panes`), and at
  zero `page_turns.rs` sees any that came or went, also by a link that leads
  to no `focus`, with the tabs over them; where no pane comes, goes or moves the tabs
  still do. The exception is a pane that goes, or makes room, for a thread that still
  loads: it slides. `motion_preview.rs` is the
  little window of the setting.

A change of the look (theme, light and dark, code colours, font) reaches what is
already drawn: every restyle gives the look a new `stamp`. A memo names
`look.stamp` in what it depends on, and a list with a version passes it through
`Look::versioned`; one that does neither keeps the old colours until its content
changes. A test changes the colours of a drawn thread and compares it with a
window started with them.

Missing against the web app: the icons of search results (a palette sign
instead); `color()` of culori's own `--hsv`, `--lab-d65` and `--lch-d65`; a
theme's style sheet; editing a theme's name into another installed one does not
merge them.

### The themes of a server

As in the web app, one server speaks for the themes: the one on this computer
(the one the app looks after, else another saved at a loopback address),
whichever server is shown. A server elsewhere is not asked for its themes.

- What it publishes is kept in the device's settings (`environmentThemes`), so
  the chosen theme is still worn while it is not there. A theme that does not
  read is left out; all together stay within 2 MiB. One installed under the same
  id stands for the server's.
- Its default theme and mode are applied once for each time they were set
  (`defaultThemeApplied`, `defaultAppearanceApplied`, by server). A default that
  names a theme that is not there yet waits for it.
- `client/src/themes/published.rs`, `app/src/app/appearance/server_themes.rs`;
  what the web app's code makes of both is recorded by
  `tests/upstream/environment_themes.mjs`. The image published beside a theme
  is not fetched: the web app shows it only where the theme's style sheet asks,
  and that sheet is not applied here.

## Compacting idle threads

A Claude thread over 200,000 tokens whose prompt cache has run out (70 minutes, or what the
provider says) is offered a compaction with its next message: the chip beside the field, and "Compact
and send" on the button. `/compact` goes first and the message waits behind it, once. The chip keeps
the whole history for that thread instead. The setting is under Providers, Advanced; a provider's own
choice goes before it. The server's "before the cache expires" is named in the conversation as such.
What decides is `client/src/turns/resume.rs`, compared with upstream by
`tests/upstream/idle-compaction.mjs`. Missing: the title "Context compacted after {age} idle" for an
answered question of Claude's own, and the fresh session of a `/clear` that has not started yet is
not taken into account.

## Small pictures and signs (row 42, `favicons`)

- A project's icon file (row 73's `project_setup/pictures.rs`) is kept on this device
  (`client/src/favicons.rs`, `project-icons.json`: pictures up to 2 KiB and SVGs up to 24 KiB,
  larger ones as a thumbnail if that is smaller, at most 1024 and 4 MiB for all servers together), so it is there at the next
  start. With the web app's limits (128 and 1 MiB, there for one server) the icons of several machines pushed
  each other out at every start. All of it is written at once, so it is written a second after the first
  change, by a thread of its own, and when the app closes. A kept icon is made into pixels when it is first drawn
  (`pictures::Icon`): with 300 of them the frame with the list came 27 ms later when all were made at once. A
  removed machine's icons go with it. It is asked for again after
  30 minutes, on a new connection and when a clone moves on; the answer's file name carries the
  version, so an unchanged file is not got again.
- Other sites (links in the conversation, the browser's tabs): the public service the web app asks
  (`faviconUrlForOrigin`), only for hosts `isPublicFaviconHost` lets out, and only in the app a
  person runs (a scene or a test names its own address or asks nothing). Source-control hosts keep
  their marks. SVG is drawn by Rune, which fetches nothing a file names and leaves words out
  unless it is given a font: icons and the file viewer give it the app's Inter
  (`project_setup::svg`), which stands for every family a file names. Not for a file with a
  character that Inter lacks (an emoji, Chinese), which would be an empty box, nor with a
  `foreignObject` or a `textPath`, whose words Rune puts in a straight line at its corner: those
  stay without words.
- `:emoji:`: only where the web app turns them, in the words of a GitHub pull request (description,
  comments, timeline) and in the excerpt of a comment's link card (`client/src/emoji.rs`).

## What is missing

See "Against the web app" in [`../native.md`](../native.md).

## The server on this computer

`client/src/first_run/`: the app uses the talia server of `~/.talia` that runs, or starts one
(`talia serve --service`, which prints no pairing link), signs in with a link from `talia pair
--administrative` (read from a pipe, over loopback) and starts it again when it ends (0.5 s doubled, five times,
then "Try again"). It is looked after while no server is saved or one of the saved ones is this
computer's (`local-server.json`). The program is `talia` beside the app's, else
`~/.local/share/talia-app/talia`; without one nothing changes. Only a server the app started is
stopped, also one left by an app that was killed. An installed service of that folder is waited
for, never doubled. What the started server prints is in `local-server.log` (0600).

A quit does not keep the window for it (`app/last_work.rs`, as upstream destroys its windows first): what was
typed is written on the window's thread, the windows go, and then a thread of its own ends the server (5 s, then
it is killed), waits for a sign-in that is being renewed (2 s) and closes the ways over SSH, side by side. Rune's
`on_quit_cleanup` keeps the process until then, 7 s at most. A second start meanwhile waits for the lock and opens
(Linux); a Mac's Dock does nothing until the app is gone. At a logout Rune gives no such time, so the quit waits
itself.

Its sign-in there has every scope, as upstream's desktop app has at its own server
(`AuthAdministrativeClientScopes`): the standard ones and `relay:configure`, without which Talia Connect
cannot be turned on for this computer. That goes for this one sign-in alone. What is paired by a link, over
SSH or over Talia Connect has what it was given.

- Which scopes those are is the server's program's to say (`talia pair --administrative`, not upstream's), so
  a newer one loses none. An older program says that it does not know the flag: then the app signs in with the
  standard scopes, and `local-server.json` has which program said so (`noEveryScope`: path, size, time of
  change). That one is not asked again, another one is. The version that the server tells is of no use for
  this: it is that of the web app. Any other failure is not written down. It is tried a few times, and again
  after the next connection.
- A saved sign-in from before is replaced by itself (`app/own_sign_in.rs`). On each connection to this
  server the app asks which session it has and what that may do. Has it all standard scopes and not that one,
  another sign-in is made. It is saved first; the client then opens a connection with it beside the one there
  is and goes over when nothing is being asked (`Gate::change`, as between two ways), and the session before
  is ended, as `replaceActiveForSubjectAndMethod` does it. The screen stays; browser pages, device screens and
  forwarded ports begin anew. The copy for a start without the server moves to the new token's name
  (`Keeper::goes_by`).
- No session with every right stays that nobody holds. Each that is made is written down by its id before the
  app is told of it (`made`), with the one it is to replace (`replaces`). One that cannot be saved is ended at
  once, and after a quit in between the next start ends all that the app does not go by. A first one that
  cannot be saved is gone by in memory until the app quits, and the next start replaces it. A maker is told from another
  process of its number by the run of the computer (`boot`). Left: a quit between the server's answer and that
  note, which are one request apart.
- A computer that is removed while its other sign-in is being made stays removed: that attempt ends, and
  none is begun for a server that is not saved.
- With a Keychain, a new token that it does not take is not kept at all, so none is in the file in clear.
- A sign-in that lacks a standard scope was made for less by somebody (`less`). It is left alone, and what is
  made in its place by itself, as after a changed port, has the standard scopes at most. An app from before did
  not write that down: then the saved session is asked, and where it cannot be, it counts as one for less.
  Removing this computer from the app and connecting to it again begins anew.
- Two running copies of the app with the same folder: one that sees that the other is making a sign-in makes
  none. Both starting at the same moment can each make one (no lock is held while the server is asked: it would
  stop everything else that is saved). The copy whose session was replaced is signed out and has "Pair again".

What the review of this settled:

- A removed "this computer" stays removed (`signed_in` in `local-server.json`); "Connect to this
  computer" brings it back.
- A sign-in made by itself takes nothing from the person: the screen of that server goes over to
  the new connection as when it is paired by hand, a pairing screen with something on it stays,
  and a server elsewhere with the same id is asked about before it is replaced.
- Exit 78 (another still has the folder) is tried again soon, then 2 s after each. It is spoken of
  three minutes after the first one; each start waits up to 10 s for the folder itself. A server that has
  not answered for three minutes is spoken of and waited for, not killed (a long migration).
- A record that gives no sign-in and is of no known server is doubted once: its process id and
  port may be another's by now.
- The pairing code goes only to an address that can be listened on here.
- Left: with a Keychain or a held lock, a switch not answered yet can be followed by the choice
  made before it, so the next start shows that server. Nothing is lost.

The Mac bundle carries `talia` (`native.yml`, `release.yml`).

## The welcome

Where the server on this computer has no projects and no threads, the window says so once
(`welcomed` in the app's folder; a server that already has something sets it silently).
`client/src/first_run/welcome.rs` has the web app's rules (what an agent is, which folders are
picked, groups, the words), `app/src/first_run_view.rs` draws.

- Three pages (`app/src/app/welcome_pages.rs`): agents and projects; "Import from T3 Code", where the server found one; Talia Connect
  (see "The setup after a sign-in"). A page that has nothing to ask is left out. Which of the later two is shown is kept in the device's
  settings (`talia:first-start-page:v1`), so an app that is closed on it goes on there.
- Agents: the three first ones always, the others once they are on this computer (else behind "Add
  more agents"). There "Browse" opens the providers' "Add provider" at the ACP Registry over the welcome
  (`welcome_browse_agents`; the wizard stays while the settings are closed). Sign in (the app's dialog, else the command for a terminal, with the settings' own
  program), Turn on, Check again, "Update" (the providers' page) for a version that is known not to
  work. They are refreshed as the welcome opens. An agent that is not there has the providers'
  page's part about its program (`updates_view::install`) where the server can install it, else
  words and its vendor's command.
- "Set up all" turns on what is off, installs all that is missing at once, and opens one sign-in
  after another, each once its installation is over (as the web app after the pin, `6deba9acf3`).
  An installation that fails or is cancelled is left to the agent's card, and the next one follows.
  Nothing closes an agent out of the run but that: the web app's per-agent "Cancel" is not here.
- Projects, once an agent is ready: "Find my projects" (`agentSessions.scan`, with usage access as
  asked by the box; again when another agent is turned on), the list with each folder's agents,
  threads and age, then a project and `agentSessions.import` for each picked folder, one after
  another, and a new thread in the first that got history. What is not on the screen is not
  imported.
- What was picked, and that "Start" was pressed, is in `import.json` (0600) in the app's folder, for
  this computer's server only. An import that was cut short (the app quit, the server came back at
  another port, the connection went and stayed away) or had a folder fail does not mark the welcome
  as done: the next screen of that server offers it again. Create and import are sent again after a
  broken connection, with the same command id, and the server leaves out what it has.
- On a server that lists sessions one by one (`agentSessionList`, talia's own) the projects' part is
  that list instead: `client/src/first_run/sessions.rs` (rules), `app/src/app/sessions.rs` (state and
  import), `app/src/sessions_view.rs`. Folders with their sessions, a box for each and for the folder,
  a search over titles, first messages and folders, "Last 30 days", "All" and "None" for what the
  search leaves. Ticked at first are the last 30 days, without what is here, was deleted in talia or
  comes with T3 Code. The import goes folder by folder and says "Importing 12 of 42…"; the page then
  says what came and lists what did not, with the reason, until "Done". At the first start that page is
  passed over when all came. The session ids that were ticked are kept in `import.json` too. A list of
  up to 30 sessions is shown open, longer ones by folder; an open folder shows 30 rows and "Show more".
- Settings, Projects, "Import projects and their threads" opens the welcome at the projects, which are
  then above the agents, also without a ready agent; "Back" and Escape leave it.
- Settings, About, "Welcome page" opens the agents and projects again. It is that page alone: T3 Code's
  card stands on it, Talia Connect is not asked (upstream's link skips its sign-in step), and no page
  is written down to come back to after a restart. "Back" and Escape leave it.
- Import from T3 Code (`appImport`, talia's own: the server found one on its computer): a page of the first start, after what was
  picked before is through, with "Import" and "Skip for now"; a row in Settings, Projects;
  and a card in the welcome that is opened from there. On that page "Import" is written down and begins after the last page, whose place its
  thread would take otherwise; the page is forgotten before it begins, so it begins once. Its button opens a new thread and sends the first message (`client/src/first_run/app_import.rs`,
  `app/src/app/app_import.rs`); the agent does the rest with `talia_import`, which it knows as `import_from_t3_code`. It is one agent on this machine, in the project's
  own folder on the branch that is there, whatever new threads usually get: a new worktree would wait for a branch, and
  "Auto balance" for a machine. The thread takes the default model if that is one of
  Claude or Codex, else the first of these that is ready, as only their adapters can ask the person. None: the button says so.
  "Also copy API keys" (`appImportKeys`) is a box at each of the three buttons, off until the person ticks it. With the tick the server
  is told which thread may bring them, before its first message goes (`appImport.allowKeys`), and nothing is sent without its answer.
  A thread that could not start is taken again by the next press: the app keeps what the server heard of it and says so when the box is another by
  then (`allow: false`).
  The tick goes away once the message is held, so one that could not be sent keeps it. It
  is written down nowhere: an app that is closed between the page and the import forgets it, and the keys are entered by hand then.
- While the welcome is in front, keys and menu entries for what is behind it do nothing (zoom, full
  screen and quit work).
- Left out: the web app's phone section (T3 Connect) and telemetry notice (talia sends nothing).
- Missing: the ACP registry's "Browse" (Add provider has no registry yet); the row that puts
  `talia` on the command line's PATH (the web app asks its desktop shell, and talia's server has no
  call for it).

## Going back to a message

"Edit from here" under a sent message (the row shows on hover) takes the thread
back to before it and puts the message into the field again. The web app has no
other way to edit a sent message. `client/src/rewind.rs` decides everything
(which messages have the button, what the dialog offers, what is refused, when
it worked); `app/src/app/rewind.rs` acts, `app/src/rewind_view.rs` asks.
`rows::user_buttons` is the row: one line adds a button.

- It deletes the later messages, and with "Revert files too" the later changes
  in the thread's own worktree, a person's edits included.
- Attachments are read before `checkpoint.rollback` is sent, so a file that
  cannot be read stops it while nothing is gone.
- An accepted command is not a done rewind. It is done when the thread shows
  it, and after 120 s the app says it has not. A try that was given up is kept
  until it fails or another does its work, so its message still comes back.
  Pairing the same server again gives up one that was not answered, and says so.
- `checkpoint.rollback` is sent once. Kept over a broken connection it could
  later discard a turn that another window had run meanwhile.
- The server takes a rewind while a message is on its way, so the app does not
  offer one until the thread shows the message (by the server's sequence).
- A turn that a notification woke counts when the target is chosen.
- Comments on lines and excerpts of a terminal go back into their stores
  (`restore_line_comments`, `keep_records`) and their links stay chips.
- Where the thread's own snapshot is missing, `workspace.taskFolder` is asked,
  and "Revert repositories too" is offered when a repository can go back
  (`rewind::file_restore`).
- Missing: a target after a failed run on another provider, a button on the
  first loaded message while older history is not loaded. A message with element
  or preview context, a comment on a pull request or a reply to a response is
  refused here. A reference to a thread or a machine comes back as its name
  only; the web app restores the reference.
- The message is only in memory until the thread shows the rewind: quitting in
  between loses it.

## The palette's other entries

After the web app's list, read from its sources (`client/tests/upstream/palette-entries.mjs`), with
their words, order and keys: new thread without a project, choose workspace (a new thread), go to
file, search project contents, pull requests, workflows, copy (what is in front, and the thread's
link), prompt links, link a pull request, linked items, restart agent session, snooze and wake,
regenerate title, continue on another machine, "Copy other", "Open beside…", "Layout…", the focus
of the window's next and previous part, pin project, every setting as a row, find in the thread,
subagents, split terminal, new project, the boring sidebar, "Use talia in another app (MCP)" (its
window opens over Settings › Access) and the entries of the thread's own menu (new thread on the
branch, move to project, turn into project, groups, auto-settle). A row the web app greys stays in
the list and does nothing (`Command::Off`). In a split window an
entry acts on the pane with the keyboard. `app/tests/it/palette_rest.rs` holds every entry of the
web app as present or named as absent.

A prompt link is the web app's (`client/src/palette_rest.rs`, held against `promptLinks.ts` under
Node) at the server's own address, not the hosted app's; so is "Copy thread". Which hosts may be
named as a repository is the server's `provider` of the identity, not the web app's own reading of
the address.

Absent, each a row of its own (files under `apps/web/src`):

- Find on a browser page: the web app has it only for the desktop app's own web view.
- Pop out into a window (`threadActionMenu.logic.ts`): the app has no second window.
- Triage, custom frontend, design system.
- App icon (`CommandPaletteThemeItems.tsx`).
- Fill the window, the sheet of shortcuts, rows of workspaces (`layout/`; the last behind Labs).

## Links of answers

What a link names is decided in `client/src/links.rs`, held against the web
app's own functions under Node (`client/tests/upstream/links.mjs`). The screen
is `app/src/links_view.rs`, its state and requests `app/src/app/links.rs`.

- A press on a link to a pull request or an issue of a project opens it beside
  the thread, a thread link opens the thread, any other web page the browser.
  With ⌘, Ctrl, Shift or Alt everything on the web goes to the browser.
- A thread link is a chip with the thread's title, as in the web app. The words
  of the answer are rewritten for that before they are drawn. A thread the list
  does not hold (archived) is asked for once with
  `orchestration.getThreadLinkMetadata`; the last answer of a turn counts too.
  A new title redraws only the rows that link to that thread.
- A quote over a chip quotes what the answer was written with there.
- A card opens after 350 ms under the pointer and closes 120 ms after it left.
  A pull request or an issue is read when its card opens, once, and kept.
- As in the web app a pull request or issue link carries no state of its own:
  the state is in the card.
- `<details>` in an answer is a part that opens and closes, written open or not.
  The renderer drops HTML, so `client/src/details.rs` cuts the answer around it
  (held against the web app's reading, `details.mjs`); `app/src/answer.rs` draws
  it. A text keeps its number whether it is shown or not, and quotes count by it.
  A part is open while the find bar stands on its answer.
- A right press on a web link or a file link has the web app's entries in its
  order (`app/src/app/link_menu.rs`). "Open diff" takes the newest turn that
  changed the file (held against `findLatestTurnChangingFile`).
- On a page a pull request link opens the Pull requests page and an issue link the
  Issues page, whose filters stay; so does a pull request linked to an issue. Any
  other link goes to the system's browser. The web app opens a pull request named
  on its Issues page beside that list. A right press there offers the system's
  browser and "Copy Link": no thread is there to link to.

Differences from the web app in these two:

- Link reference definitions outside a `<details>` are not seen inside it.
- "Preview media" opens the file panel.
- "Open diff" does not look at other repositories under the thread's folder.

A link to a forge's page has that forge's mark before it (`forge_signs.rs`; the pictures are made from the
web app's artwork by `app/assets/forges/make.mjs`). The card of a link to a comment or a commit of a pull
request shows that comment or commit (`client/src/link_subject.rs`, from `pullRequests.activity`). A Linear
link opens its issue when a tracker account reaches its workspace and a project reads Linear;
`issueTrackers.list` is asked once, and only after an answer holds a `linear.app` address.

The two link settings are there: "Open links in" (Settings, Browser) sends a web page to the thread's browser
where the server has one, and "Open pull requests in talia" (Diff) off leaves a pull request to the same rule.
A key held with the press still means the computer's browser.

A thread chip with a known project has the project's icon as its picture, as the lists do
(`project_setup_view/icon.rs`, `mark`): the chosen drawing in its colour, the chosen letters, the picture
the server found, else the two letters of the name on its colour (`project_mark.rs`; the letters are
drawn from `assets/letters`, made by its `make.mjs`). A pill takes only a picture, so a project whose
icon is an emoji has its name's letters.

Missing:

  Letters that are not A to Z or digits (of a name, or chosen) keep the chat sign on a chip.

## A page an agent showed

It is drawn on this computer: [native-html.md](native-html.md). An app of an MCP server still runs in
the server's browser and its pictures come over a socket (`app/live_html.rs`, `live_html_view.rs`,
`client/src/html.rs`): they take the pointer, wheel and keys, two run at once here, and the one looked
at longest ago makes room. The app's shortcuts that are chords the page also hears stay in the app, as
in the browser panel, and in the side chat a scroll it did not take goes nowhere.

## Workflows page: what stands beside a run

A run's linked issue, pull request or thread opens beside it on the page, the
problems of a definition are marked at their lines, a workflow's own thread
opens with "Workflow started" and its plan in place of the script, and a kind
filter that hides every question says so. The runs of another connected server
are picked in the page's header. Details are in
[native-workflows.md](native-workflows.md).

## Getting around in a long thread

- The button to the end (which names a waiting approval), previous and next turn,
  the overview of the user's messages at the left and find in the thread (⌘F) are
  `navigate_view.rs` over `app/navigate.rs`, one state for each pane. What the web
  app computes for them is `client/src/navigate.rs`, compared with its code under
  Node (`client/tests/upstream/navigate.mjs`).
- A side chat (a subagent or a thread beside a run too) has a `navigate::State` of its own, in its `Chat`; what is for both takes
  `side`. With the keyboard in it, find, "Copy reference" and the turn keys are its own. Otherwise than in the web app,
  which has one find in a window, the thread and its side chat can each have one open. A side chat is followed as a whole, so
  a hit is never in turns that are still to be loaded. It has no overview and no button to its end.
- A side chat that goes to a tab, to the side panel or below the chat is another list in another pane. The mark of
  `line_stays.rs` that is mounted with it asks where it was read before (`navigate_view::comes_along`), so its first frame
  is there: with the shown hit at the same height, if that was in sight and has room there, or with the same words at the top. A linked thread too. Closed and opened again it is
  at its end. The keyboard goes to its find if it was there (`tabs_view::focus_moved`), and else to its field, as for any tab.
- Shown in two panes, a side chat has one find and one field, but each pane has its own rows in sight (`State::sights`), which
  the turn keys go by. Only the pane with the keyboard hands out the field. Tab gives a field the keyboard before its pane has
  it, so the field is told once the pane does (`Main::side_caret_came`). On a Mac that is the next stop after the other one.
- Where the server says `threadFindProgressive`, find is a stream: the first hit is gone to at once, and
  "Counting…" stands where the numbers will. "Next" and "previous" pressed meanwhile are gone when the count
  is there; the web app greys them, and shows "1/…". A count that finds the thread grown ignores its first hit.
  Words that are typed on, a closed bar and another thread end the stream, so the server stops searching. An
  older server, and one without a connection, is asked the one question as before.
- The conversation and its field keep 48 points on each side in a pane of 360 and more, 24 in a narrower one
  (`Main::lane_pad`, set as the pane is drawn), so the overview's marks are seen beside a side pane too.
- An overlay finds its anchor by one exact key, which must be the pane's own:
  they are placed by a line above and one below the conversation.
- `scroll_key_to` reaches a row that is not mounted. `Runtime::click` first lands
  every motion, which takes a scrolled-up conversation to its end: a test there
  presses with the pointer.
- "Woke" is put away from the alarm that the row's clock becomes.
- Find's words are marked in what the server searches: answers and plans where
  their Markdown is made, the words of a message and the answers of a question
  card as plain text. A row whose hit may be folded inside it (a long message,
  what an agent or a task sent, an answered question) is opened for the hit and
  stays open, the script of a workflow's thread too; a long plan shows whole
  while there are words in the field.

## Settings: source control and issues

`trackers_view.rs` over `app/trackers.rs`, calls and reading in `client/src/trackers.rs`.
Built: what the server finds, tracker accounts (connect, add, replace, disconnect), GitHub
and TanStack Source tokens by host, Bitbucket's and GitCafe's credentials, links that make
a token, and the "offer when adding a project" switch. A token goes only into a private
call; a removal names what it was asked for. GitLab, Forgejo and Azure have CLI sign-ins
only, in the web too, so there is nothing to store for them.

Also built: how commits and pull requests are written (style, own instructions, templates,
writer model), review guides with their model and instructions, agent credits and the default
merge method (`trackers_writing_view.rs`, rows of `client/src/preferences.rs`); GitHub's
account rules per host, owner and repository, and the tracker scopes a project reads
(`client/src/trackers_rules.rs`, held against the web app's code, `app/trackers/rules.rs`,
`trackers_view/rules.rs`).

An account's login is neither drawn nor said until it is asked for: a "Signed in as" line
or a GitHub account line is a button that shows its own, and the account rules have one eye
for all of theirs, as in the web app. Leaving the page hides them again.

What is left, with the web files (`apps/web/src/components/settings/`, commit `6deba9acf3`):

- Signing in with the GitHub app is not in this version, and the page has no button for it:
  `SourceControlAppSignInSettings.tsx`.
Math: `$…$`, `$$…$$`, `\(…\)`, `\[…\]` and ```` ```math ```` are typeset when the web app's setting "Render
math" is on (off by default, kept on the device; Appearance). `Look::typeset` must wrap every `Markdown`:
Rune typesets on its own since its `math` feature is on. The rows' memo keys on `rune_kit::math::version`.
What counts as math is Rune's parser, held against the web app's in `tests/it/math.rs`; it differs on a `$`
right after a letter or digit, `$$…$$` and `\[…\]` inside a line, and `\(…\)` starting a paragraph. With the setting off
an equation alone on its lines shows as a code block (the web app leaves the words). Rune runs RaTeX (wasm in
`wasmi`), not KaTeX. Cost: release binary +2.4 MB (91.9 to 94.4), eight crates more, build time about the same.

## The connection after a wake, a lost stream, a large write

- A wake (window seen, another network, a machine that slept: `client/wake.rs`,
  `app/waking.rs`) tries every server's connection at once and pings a live one. A plain
  focus wakes too, at most once in five seconds; upstream's never reaches its connection.
- A socket on a cut line says nothing (`client/silence.rs`). At rest: a ping after 10 s without a frame, the end after 15 s.
  A request that no frame follows for 1 s, another network or a sleep opens a second connection beside the socket (0.5 s after the ping,
  0.15 s after a sleep). It takes over when it is open and the socket is still silent: at once in the network at home and after a sleep,
  elsewhere after 2.5 s. Upstream first asks the host for its description and ends the old one before it dials.
  After a request the old socket has as long to answer as the new one took to open, at least 0.25 s, and 2 s where that was more than 0.5 s:
  the server was held up then and answers on both at once when it goes on. Else a secret that was just sent would be told as lost.
  One that does not open is tried again after 1, 2, 4 and 8 s and leaves the session of Talia Connect as it is.
  Not while a long message still moves, not before the server has said something, and after a request only every 30 s.
- A dead socket is closed with linger 0 (`transport::Cut`), or the system would send what it holds when the line is back: a "Stop" that was
  told as lost would end a later turn. What ssh, a tunnel or the network already has cannot be called back.
- Small writes go out at once (`TCP_NODELAY` in `transport.rs`, as a browser's and the server's do). Held back, each waits until the
  server has got the one before, so a terminal's `Ack`s let one piece of output through for each round trip.
- The computer's proxy (`proxy.rs`, called by `transport.rs`) leads to `https` and `wss` addresses outside; the web app has it from
  its browser. Linux asks the desktop (portal `ProxyResolver`, which also runs PAC scripts), a Mac's settings are read with `scutil`
  (its PAC scripts are not run). `https_proxy`, `all_proxy` and `no_proxy` count where the system has no proxy. It is told a name and a
  port (`CONNECT` or SOCKS 5), and the machine's certificate is checked behind it.
  - Never by it: this computer, a network at home, Tailscale, names without a dot, `.local`, plain `http`, and SSH. So that a name of a
    machine at home stays direct, it is looked up here too, at the same time (1 s longer at most, then not again for a minute). One near
    number among several is enough.
  - The portal says `direct://` both for a host that is left out and where nothing is set, so `gsettings` (KDE: `kioslaverc`) is asked
    which it is before a variable counts. Where `gsettings` is not installed there is none: else a slow portal would cut off everybody
    without GLib's tools.
  - "Could not tell" is a third answer: no portal, one that breaks off or is late, a script that is not loaded, a `gsettings` or `scutil`
    over 5 s. Then a variable counts, else a clear "none is set"; else it is an error and the next try asks again.
  - Nothing goes around a proxy that is set and refuses, is away or cannot be used (`Way::Barred`). Only what the settings name after it
    is tried, `DIRECT` too, and not after a "no", as in Chromium; one that was not reached comes last for 5 minutes.
  - Who has none waits for nothing long: answers count 10 s for a host and port, and are dropped when the network changes. After 100 ms it is
    looked whether a proxy is set at all; if not, the open goes on, and a desktop that hangs is left alone for 5 minutes. Where one is set,
    a script may take 8 s, and then it is an error, not "direct". A desktop that named a proxy in the last 5 minutes counts as one that has
    one. A number near is taken at once, whatever the desktop is about to say.
  - What goes wrong there is a `proxy::Fault` inside the `io::Error`, `HttpError::Proxy` and `Cause::Proxy`: 4 s to reach it, 8 s until it
    leads on. Who gives up before that asks `Trust::gave_up`, which knows that a proxy was waited for (`HttpError::late`). With a proxy in
    use nothing is told of the internet (`internet.rs`); without one the lookup of the name counts there, but not the desktop's answer.
  - Only a name and a password are given to it (Basic, from the address in the variable), no Kerberos or NTLM.
- For up to two minutes after a large message (a second for each 32 KiB, `Outbox::holds`) silence says nothing: what the system still holds
  of it may be on its way.
- A server that tells of a freeze (`lastEventLoopStall`, five seconds or more) is warned of once (`client/src/freeze.rs`).
- A thread's stream that the server ends is asked for again after 250 ms, doubled to 30 s,
  never after "not authorised". The conversation stays, with "Could not sync messages".
- Messages are written by a task of their own (`client/outbox.rs`), large ones in frames,
  so reading goes on. A command's 60 s start again when a long message has gone out. On one
  socket, Stop still follows the large message on the wire, as in the web app.
- Not tried on a real Mac: Rune's visibility, power, clock and network hooks.

## Thread groups

`client/src/thread_groups.rs` (order as the web app's, expectations recorded by
`tests/upstream/thread_groups.mjs`), `app/src/app/thread_groups.rs`,
`thread_groups_view.rs`, scenes `thread-group*`. Shown only where a server has
`threadGroupsEnabled`: the row menu's entries, the window, and a heading in the
list with "Edit group" and "Ungroup threads". Which headings are turned is kept
on the device. A heading's menu is the web app's: new thread in the group, pin,
settle, snooze or wake, edit, ungroup (`app/thread_group_actions.rs`). The jump
numbers count the list as it is drawn. A thread under a heading has the web
app's short row (`outline`; `folders_view::thread` with the project's icon): the
title and the status's sign without its word, and under them the card's other
lines, the pull request and the provider at the end. Missing: the tree's ticks
(the line beside the group is straight). The switch is on the Labs page
(`labs_view.rs`), with the other two Labs switches this app obeys (Workflows, MCP
gateway), behind the web app's warning, shown once per device.

A group has the web app's icon, colour and tint: chosen in the create and rename
dialog, shown on its heading and in the sidebar, the tint behind the Labs "Group
color background" switch (kept per device). The picker's data and rules are
recorded from the web app (`thread_groups/group_icon` in the client,
`tests/upstream/group_icons.mjs`).

In a list with headings, a thread is dragged within its group, into it and out of
it, and a heading takes its group along, by the web app's rules
(`thread_groups/drag.rs`, compared with the web app's own functions on 300 made-up
lists by `tests/upstream/group_drag.mjs`). Without the Working section the same holds,
and what runs is one of the active: the rows are those of `shell::unshelved`, and a run
moves neither a thread nor its group. Rows are also dragged to and from Settled and Snoozed, with headings and
without, and where nothing is pinned "Drop to pin" lies over the search field while
a row is held.

"Custom…" snooze of a group works over several servers, its refusals said once.
Labs has "Background compaction", which the server obeys. Missing: the Labs warning
is not drawn over the blurred rows, and a group keeps its old place until the
server answers. Against a real server, a test covers a group's icon and one drag to
pin; no other group command has been tried there.

## A section's heading that has just moved

The headings Working, Snoozed and Settled take no press of the pointer for 0.7 s after they moved by
themselves (`shift_guard::Guard::heads`). The web app guards them with its rows, but takes what follows
a sent message for the person's own move. Here that counts too: with a server further away the thread
goes to Working about a second after Return, just when the next thread is being pressed.

## The short list ("Thread list: Short")

A second list of threads, by what they need, as the `refurnish` fork has it: `client/src/short_list.rs`
(the choice, and what this device keeps), `client/src/shell/inbox.rs` (sections), `shell/remote.rs`,
`shell/short_drag.rs`, `app/src/app/short_list.rs`, `short_drag.rs`, `app/src/short_list*`. "Cards" is
the default and is not changed by it. The choice is in Settings, General, and in the palette; it is kept
on this device (`sidebarThreadList`) and holds at once.

- The sections are Pinned, groups, Needs you, Idle, Drafts, Working, Snoozed, Settled. `sections` takes
  what `across::merged` gives, `lift`, `mark` and `line` one row.
- Snoozed and Settled are closed at every start and are not the shelves of the cards
  (`Window::low_open_in_short`). A closed section or group shows the open thread's row and stays closed.
- A selection ends when the other list is chosen. Deleting several goes by where the rows were drawn
  since the question was answered (`Window::drawn_in_short`): one that has gone into a closed section
  since is kept and named.
- A wake by the clock and results that no longer count as unread move rows without any news from a
  server; here the shift guard takes both for news.
- Whole groups are pinned on this device, not on the servers.
- The first row has search, the project filter and a new thread beside "Hide sidebar" (`short_list/top.rs`),
  in a list of any width. The mark stands there from 230, and the logo from 296.
- A difference from the fork: in a list under 262 the open field takes the place of "Hide sidebar"
  too, until it closes. That is so at 256, the default width. The fork leaves them there, and at 256 its
  field then shows one letter of what is typed, or none.
- The results of a search and the project folders are those of the cards.
- Its rows move by the engine of the cards (`parts/src/list.rs`, `app/list_motion.rs`). What moves in
  the sidebar, and what does not yet as in the web app: [native-sidebar-motion.md](native-sidebar-motion.md).
- The time is given, and the views have to be of the same time: `ShellFold::observe`, then
  `ShellView::wake`. The two seconds after a stop are those of `returns.rs`.
- `Line` says where the words of the second line come from. `Line::Asks` names the thread whose
  request is to be read; its words are not in the list.
- The thread below that asked last (`ThreadRow::newest_ask`) need not be the one that marks the row
  (`ThreadRow::asking`): the line and the time go by the former, as in the fork.
- A guest's message does not take a working thread out of Working here (`Glance::runs`); in the list
  of today it does (`Glance::at_work`).
- `tests/upstream/inbox.mjs` writes the expectations and needs a clone of the fork and a built copy
  of it, not only the upstream checkout. `cargo test` needs neither.

## The list by project folders

`client/src/folders.rs`, `app/src/app/folders.rs`, `folders_view.rs`,
`folders_scenes.rs`; tests `tests/it/folders.rs`. What is listed, in which order
and what a folder says are recorded from the web app's own code
(`client/tests/upstream/folders.mjs`).

- Settings, Labs: "Boring sidebar (group by project)" and two-line rows, and the
  palette's "Turn on/off boring sidebar". Kept on the device.
- Pinned threads stand above the folders, pinned projects first and archived
  ones last; snoozed and settled stay on their shelves below. There is no
  Working shelf. A folder shows six and "Show more"; the open thread stays
  listed in a closed one, and a closed one has a dot for what waits in it.
- A folder folds by a press, or by Right and Left, and has a menu (New thread,
  Copy path, Pin, Project settings) and a button for a new thread. A thread let
  go on another folder is asked to be moved there. In this list nothing else is
  moved by hand: a row goes to a message field or onto a folder.
- A folder's row shows what the row layout does not hide; with two lines, the
  card's other lines stand under the title as one.
- "Project order" (General): last message, created, or manual. It orders the
  folders, the palette's and the pickers' projects, and the project filters.
  With manual, a folder is dragged within the pinned, the other or the archived
  ones; a save that fails puts it back. As upstream, there is no way to do this
  by keyboard.
- Kept in `project-folders.json`: what is folded, and the order made by hand.
- Checkouts join into one folder by the device's grouping rule
  (`sidebarProjectGroupingMode` and a checkout's own).
- A long list: one tree of 1500 threads takes 8 ms in a debug build, and it is
  made for each picture.
- Not built: the web app's drag animation.

## Where the session's token goes

- `client/src/store/keys.rs` opens a connection, asks on it who the server is and
  sends the signed request or upgrade on that same connection. Nothing else can
  read the token (`store::Token`).
- A connection that has answered waits for the next `GET` (`client/src/store/idle.rs`): six at most, for a
  minute, and five minutes after the server said on it who it is. Opening and asking are two ways there and
  back for each picture otherwise. They belong to one connection of the client and end with it, so none is
  used for another machine, way, sign-in or network; sleep and a change of network close them too. One that
  died without a word: after two seconds a new one is opened beside it. What changes something always goes
  on a new one, as it cannot be asked twice.
- Two are opened ahead when a thread comes on the screen (`Keys::connect_ahead`), each with the same question
  who is there, and nothing of the session goes over them before a `GET` does. Not for a thread that is here
  and has no pictures (`pictures::are_in`), not for one that is only loaded ahead, and not to this computer's
  own server, where it saves nothing. A `GET` waits for one that is coming, two seconds at most. Sleep and a change of network
  do not end one that is still coming: it lands, or gives up after 15 seconds.
- A proxy that closes the connection after every answer can no longer be used:
  the request would need a second connection, on which nothing says who answers,
  so it fails with "The server closed the connection before anything was sent."
- Left open: a server that copies the public id still gets the token, and plain
  http is open to anybody on the way. https is the answer to both.
- A video or a sound that is played here is got over the checked connection (`media_relay.rs`). "Open" on
  one that cannot be gives the system's program a signed address: the server is checked just before, the
  program's own connections are not.
- TCP keepalive ends a request on a dead connection in about a minute while it
  waits for the answer. One that is still sending ends when the system gives up
  retransmitting, or when its own time is over.
- Cancelling a dictation still forgets the recording, also while it is being
  written down. Keeping it needs a place and a button for it: not built.

## Pairing by address with this device's key (`connect/by_address.rs`, `by_key.rs`, `device.rs`)

As `preparePairingRegistration` in upstream's `connection/onboarding.ts`: the code goes with a proof of the
device's key, and the session is good with that key alone, for an hour, and renewed with it.

There is one key for this device (`device-key.json`, on a Mac the Keychain's `talia-device-key`), for Talia Connect,
"Pair directly" and these pairings, so that a machine has one device to remove. It is made when it is first needed,
whoever is signed in, and no other account service, sign-out or damaged `connect.json` changes it. An app from before
had one for each service in `connect.json`: the first use takes over that of the service in use, else the first of
another. That file stays as it is, so that app goes on with its key and its sign-in after going back. Where the first
start was with this version, that app finds no key and makes one of its own for Talia Connect: the sign-in and every
machine stay, but a machine that asks its owner about each device asks again. Forward again, the device's key counts.
While there is a key that cannot be read (a locked Keychain, or that of the signed talia) none is made.

| Way | Now |
| --- | --- |
| A link, address and code, a code of `talia pair` | bound to the key |
| "Add route" by address, "Pair again" at an address | the same |
| A machine that a linked server offers (`linked.rs`) | the same |
| The code that a starting server prints | **not bound**, see below |
| Over SSH, this computer's own server | plain, as before: nothing is sent over a network that others are on. What a server gives over SSH for its other addresses is bound to the key |
| A link between two servers | not touched, no app takes part |
| Paired before | plain, as it was: not changed, not renewed, not asked for again |
| A server without `accessTokenRenewal`, or a key that cannot be had | plain, as before |

- What is saved is the first token with `DPoP ` before it, at the place where a plain one would be. It is written
  once: both servers renew for any token the session had, also one that is over (`talia-auth`'s
  `dpop-renewal.json` has upstream's answers), so what follows is in memory only and nothing is lost by a crash.
- An app from before reads the file as ever, sends that text as a plain token, hears 401 and says "Pair again". Its
  other machines, and this entry, stay.
- `ByKey::next` is the one place where the end is moved. As in upstream a session ends when it was not used for 30
  days; a plain one ends 30 days after it was made.
- A key that is gone, or that is of another device, is not made anew for a server that was paired: "Pair again".
- Who removes the device at the machine ends every session of its key there, and its unused codes. So this computer's
  own server, when it was paired by a link and gets a sign-in with every scope, keeps the one before until that runs
  out (`Marker::by_key`): to end it from the new one would end what else the key opens there.
- A session whose first renewal is refused is tried once as it was saved: pairing may have had no answer to whether
  it is renewed, and then its first hour is still good. Not when the server says that the session expired or was
  revoked: then nothing more is sent.
- What the server says of the end is kept (`Unopened::SignIn`), also where it refuses the socket: "This device's
  session on … expired" or "… access to … was revoked", with "Pair again". A machine that does not answer is only
  away: what the app holds stays, and it tries again.
- A proof is for an address. Behind a proxy that changes `Host`, or does not say `X-Forwarded-Proto: https`, the
  server refuses it (`request_mismatch`), and the app says what the proxy has to pass on. It asks for no plain token.
- `http::own_session` has no key. `first_run` asks with it what a saved sign-in of this computer's own server may
  do; for one that somebody paired by a link it hears nothing, and takes it for one that may do less.
- **The code that a starting server prints** (`talia serve`, `t3 serve`) buys a bound session for one hour that is
  not renewed. Nothing says so before. In upstream's app one pairs again after the hour. Here the app asks at once
  for a renewal; if the server refuses the session itself (401 `invalid_credential`, not only the proof), it uses
  the session to ask for a code with the same rights and changes that for a plain token at the same address: a fixed
  30 days, not bound to the key, as such a code gave before. It is not bound on purpose: with a proof
  the second code would give a session that is renewed without end, more than the server means such a code to give and
  more than upstream has. So removing the device's other sessions does not end this one. If one of the two steps fails, the unused code
  is taken back, the hour stays (saved with `DPoP-hour `), and the app says that it must be paired again then.
  Nothing is tried twice. The first session ends after its hour, and until then the machine lists the device twice:
  the new session cannot end it alone, as removing it ends every session of the key.
- Over plain HTTP somebody in between can say "not renewed", or leave `accessTokenRenewal` out, and get the plain
  pairing of before. Upstream believes the second one, too.

## Talia Connect in the app (`client/src/connect/`, `app/src/app/connect.rs`)

Signing in to the account in this app, and machines that are reached through it.

In the window `app/src/app/connect.rs` is the one place that knows of it. `App::connect_who` says
whether somebody is signed in, and as whom; `App::sign_in_to_connect(then)` opens the sign-in in the
browser and calls `then` once, with whether somebody is signed in when it is over. The account's page
with its machines is `Main::open_settings(Page::Connect)`. Only the real app
has an account; a picture or a test has none, or gives its own (`App::use_connect`).

- `Account` lives as long as the app, on a thread of its own: a renewing token is good once, so no
  window or connection that ends may take a renewal with it. An app that closes waits for
  `Account::finish`, which says no when the renewed token is not on the disk.
- Two running apps take turns by `connect.lock` (20 seconds at most, as the other may have a question
  of the Keychain open). One hears that the other signed out when it next asks the service, and within
  a minute while a machine is open over Connect; until then it goes on.
- `connect.json` beside `sessions.json`: the sign-in, for each service apart; `device-key.json`: this device's key.
  With a Keychain the two secrets are there. They are not in `keychain-entries`: an older version of
  the app removes every entry there that no session names. The key stays after signing out, as
  upstream's does, so a machine that approved this device knows it again. A talia that may not use the
  Keychain (self-built, or its signature could not be checked) has the same folder: it changes nothing
  of a place that has something in the Keychain, and cannot sign in there.
- The sign-in is of the app's own kind: another OAuth client than that of `talia connect`
  (`TALIA_CONNECT_APP_CLIENT_ID`), and `client=app` for the page. The service opens machines for this
  one alone; the command's lies on servers, where agents read files. It comes back to port 34338,
  34339 or 34340, and there is no code for another device, on purpose: whoever talked a person into
  typing one would have all machines. Without a browser the address is there to be copied.
- Only `invalid_grant` ends a sign-in; after any other refusal of a renewal the app tries again. A
  token that the service turns down before its end is renewed at once, as the clock may have been set
  back, but not twice within ten minutes. A renewal that did not come about is tried at the next use.
- Signing out tells the sign-in service that the renewing token is over, and waits for no answer.
- A lost computer's app is signed out on the page (`connect/service/README.md`, 13). For that the app tells the page the
  thumbprint of its key (`key=`), gets a code of one use behind its `state`, and shows it to the service once, with the
  computer's name and system. From then on every request with the account's token also carries a proof of the key.
  - "Sign in" waits two seconds at most for the files that hold the key, one for a read that is under way in this app and
    one for the files: another running app, or a question of the Keychain there, would keep the browser shut
    (`DeviceKey::key_soon`). Then the browser is told the key that was known
    before, or none. The question that this read itself asks the Keychain is not cut off; one that another part of the app
    asks cannot be told from a lock. If the key on the disk turns out to be another one, or none was told, the code does
    not count. That changes nothing until a computer was signed out in this account. After that the person is signed out
    once with "Talia Connect needs a new sign-in from this app", and the next sign-in, which reads the right key, holds.
  - The code is shown when a token is asked for next, not at the sign-in. An account in which nobody was signed out yet
    takes a wrong or late code without a word, so the app believes only the list (`Apps::confirmed`), and says on the
    account's page when it has to be signed in once more.
  - "Signed out from another device" (`Shut::Ended`) drops the tokens **and** the key, here and in the Keychain; the next
    sign-in makes a new one. Two running apps: one that still has the old key in memory reads it again first, and leaves
    a newer sign-in alone (`DeviceKey::forget`).
    Servers that were paired directly are bound to that key and have to be paired again, also those outside the account.
  - Only a no to a request that carried a proof ends the sign-in. Without one (the Keychain is locked, another running app
    has the files) the refusal is about the missing key, and the app stays signed in (`Inner::refused`).
  - Somebody who signs out here and is then ended on the page meets "Signed out from another device" once at the next
    sign-in: only the service knows that the key is over. That drops it, and the sign-in after it works.
  - The machines ask nobody, so an app that is connected tells them the keys that were signed out
    (`Main::end_signed_out`): only where this session may already change who has access, each key once, also those that are
    not in the list since they were paired by a link. A key that comes in once more is told again. What the service says
    there can only take devices away.
  - With a service or a page from before all this the app signs in and works as it did.
- When the browser has come back, with a yes or a no, the app comes to the front (`Account::takes_return`, as
  `focusWindow` of `@clerk/electron`); not when nobody answered in time. Whether the system lets it is the system's word.
- "Manage account" opens the settings of our page, whose account menu at the foot has Clerk's pages: the app has no
  session of Clerk's own to show them.
- The browser stays signed in there when the app signs out, and `/connect` sends whoever is signed in straight on. "Use
  another account" adds `choose=1` to the address, and the page waits and lets the person choose; a page from before that
  sends them on. With somebody signed in it signs out first, with the one question of a sign-out, and the sign-in begins
  only once the machines of the old one are leaving (`App::goes_on_to_another`): a new sign-in forgets which of them the
  person let go of. If it comes to nothing, nobody is signed in, and the page says so (`State::no_other`).
- The sign-in stands below the settings' list and does not scroll with it. The search finds it and the account as
  "Talia Connect account" (`preferences::CONNECT_ACCOUNT`), which upstream's search does not.
- The kind of a session is a property in `store/keys.rs` (`Way`), so everything that sends through
  `Keys` works over Connect. A request has `Authorization: DPoP` and a proof of its own; a ticket in
  a path is proven as well. A 401 is answered with one new session and the request again, once.
- The socket is opened with the same two headers on `/ws`, as upstream's mobile app does
  (`directWebSocketHeaders`), not with a ticket and a proof in the address as its web app does: one
  round trip less, and no secret in an address.
- Unlike upstream, the machines' sessions are only in memory, and a machine that gives a token
  which is not bound to the key is refused.
- Everything holds the number of the sign-in it began under (`turn`). Signing out changes it, so a
  late answer is dropped, an open socket and a forwarded port close, and a machine of before is not
  connected to again. `State::Blocked` names the way out: pair, sign in, or link the machine again.
- Compared with upstream's code by `tests/upstream/connect.mjs`: proofs, device codes, refusals.
  `connect/tests/stand_in.rs` is the service of the tests; `tests/it/connect.rs` puts a real server behind
  it.
- `connect/roster.rs` is the list of the account's machines and how each is; `Account::refresh` asks
  for it at a new sign-in, when Environments or the account's page opens, and by their button. It is
  of one sign-in and empty after it. How many tunnels the account may have comes with it, from
  `GET /v1/client/t3chat-link`: only for "2 of 5 tunnels in use", which is not there until the service has
  answered. It stands on the account's page and, for whoever is signed in, at the switch in Sharing & access. Nothing here refuses a machine by that number; the service does, and its refusal names its own.

### What is seen of it

- A machine of the account is a saved server like any other (`connect/saved.rs`): an entry of
  `sessions.json` with an address that leads nowhere (`https://<of this sign-in>.connect.invalid`) and
  no secret, as a server over SSH has one. So the list, pins, drafts, the copy for a start without
  the server, renaming and removing know nothing of Connect. The real address comes from the service.
- Machines come by themselves, and connect. Not this computer's own server, not one of a version this
  app cannot speak with, and not one that was removed on this device: `removed-servers.json` keeps
  those until they are added again or somebody signs in anew.
- A machine that was paired, or is reached over SSH, stays as it is until "Add route" is pressed: see
  "Several ways to one machine" below.
- When the sign-in is over (here, by another copy of the app, or ended by the service) its machines
  leave this device. What is kept on the disk stays there for when they come back: message drafts, drafts
  on pull requests, messages that wait to be sent. A sign-in that could not be read (a damaged file) is
  not over: nothing leaves, each machine is there with that reason and tries again, and goes on by itself
  once the file can be read.
- What is on a screen alone (`App::lost_with_screen`: unsaved files, words on issues, a rewritten title
  of a pull request, what is typed into a card, and everything that a quit asks about) does not go
  unasked. That last part is one list, `Main::unsaved_work`: a changed workflow definition, a typed
  secret of a provider, unfinished line comments. The quit, "Remove" and the sign-out all read it, so
  something new that can be left unsaved goes there. "Sign out" names it and asks. After an end that nobody asked for the machine stays, not connected, with a
  notice that says why; signed in again its work goes over to the new connection, also an issue that is being
  rewritten, but for what is typed into a card and a typed secret, which is told. It leaves once nothing is unsaved and it is not on the window, by "Remove",
  or at the next start. The web app asks nothing: signing out takes the machines at once, with their drafts.
- Coming and going is judged by what one running app knows, and done under the store's lock
  (`store/of_account.rs`), where it is looked at again: a server with a way of its own is neither
  written over nor removed, also while its pairing waits to be saved, and a copy of the app that is
  signed out leaves the machines of one that is signed in alone.
- Other machines are offered the address that the account has (`App::link_urls`), never the one that
  leads nowhere; over SSH there is none to offer.
- A machine that is taken out of the account, here by Deregister or on another device, goes from the saved servers
  (`dropUnlisted` of upstream's `registry.ts`, newer than the pin, where it stays). Two lists in a row have to be without it, and one
  that failed is none. Its drafts stay, and it comes by itself when it is linked again; a person who removed it has to add
  it. It is told, unless this app took it out. What is on its screen alone keeps it there, as at the end of a sign-in.
  One that is listed with an address that is not used here is listed. What its pages kept, its tabs and that it was switched
  off stay too, noted in `dropped-servers.json` until the sign-in ends (upstream's `dropUnlisted` keeps its cache). That such
  a machine does not link itself again at its next start, which upstream repaired with this, was never so here: the
  keeper holds the link as taken out until somebody asks for another one.
- The first screen (no server yet) offers the sign-in beside pairing.

### Several ways to one machine (`routes.rs`, `client/ways.rs`, `store/ways.rs`, the app's `server_ways.rs`)

- The order, how long each way gets and what a failure of one says about the others are upstream's
  (`connection/routes.ts`, `connectOverRoutes`), and `tests/upstream/routes.mjs` runs that code.
  One change of it is newer than the pin: once a farther address has answered, one at home that is silent has 100 ms
  left of its 500 (`GRACE`; an SSH way or the account counts as no answer). The script puts it into the pin's driver.
- The client's one worker for a machine chooses the way; the app only says which there are, in their
  order (`Action::Ways`, all of them each time), and reads which one is used (`View::way`). So there is
  one screen and one set of drafts, whichever way it goes. `App::tell_ways` compares what is saved with
  what the client was told (`Main::told`) and is the one place that tells it.
- Going back to a better way is looked at every 60 s, and at once when the network came back, the machine
  woke, SSH is up again or somebody presses "Retry now". One where nobody answered is left out for longer each
  time, up to half an hour as in upstream, but only while the app is hidden (`Action::Hidden`: the window is out of
  sight or closed). While somebody uses the app it is asked every second minute (`LONGEST_IN_USE`), and at once when the
  window is seen again and the last look is a minute old. The long waits stay for an address at home
  (`Route::is_at_home`: away from there nobody answers for days, and coming home is a change of network, which looks at
  once), for one that waits for the person's yes, and for one that refused (`Why::Refused`), as each try may send
  the sign-in. A look is one request for the machine's description, without anything of the
  session (over Talia Connect it is a whole try): 30 an hour in use for each better way that is not at home, two an hour (five in the first) for one at home
  or hidden.
- The system does not say that Tailscale went off and came back: on Linux rune tells of a change of the default route's
  interface, gateway or numbers alone (`rune-host`, `platform/network/linux.rs`), and Tailscale is none of these unless
  everything goes through an exit node. On a Mac it is what `nw_path_is_equal` says of the default path, which was not
  tried. So the client reads this computer's numbers itself (`ways/tailscale.rs`): every 10 s while a farther way is
  in use, each minute while hidden, and while it waits for the next try. A new one has the better ways looked at at once,
  and once more after 15 s, as the number may be there before Tailscale gets through; what refused stays left out.
  An address on Tailscale that there is no session for yet counts as a better way for this: it is asked for one then
  (`Worker::waits_for_tailscale`), unless the machine said no.
  That is a call to the system and sends nothing.
- A way that did not hold stays behind for five minutes whatever of this happens (`COOL_DOWN`), but for Talia Connect
  after "Retry now" (below).
- Unlike upstream the better connection is
  opened **beside** the old one, and takes its place only when nothing is under way that could not be
  asked again (`Worker::is_asking`): a command, a one-time stream, a request that changes something, a
  dictation that is written down while it is said, a link that is being made or ended. Upstream ends the
  old one first. A command that waits is sent again under its own id, as after any break. Plain reads hold
  nothing up: the next connection asks them again. If something else takes longer than 10 s, the better
  connection is let go and looked for again after 60 s, not at once.
- What has a socket of its own on the old way begins anew as after a break: the pages of a remote browser,
  the screens of devices, forwarded ports.
- Every request, socket and forwarded port is held to the way it began on (`Keys::pinned`), with what opens
  that way: the token of a pairing never goes to the account's address, nor the other way round. Each
  way has to say the machine's environment id before it is sent anything. That is asked of SSH's door too,
  which upstream does not do.
- A refusal by the account says nothing about the machine: its own way goes on being tried, and "Sign in" is
  offered only where there is no other way.
- `sessions.json`: an entry keeps its four fields for the first of the machine's own ways (over the account
  only when there is no other) and has `routes`, all ways in their order, once there are several. An older app
  does not know `routes`: it goes by that own way, and drops the others when it writes the file. In a Keychain
  each own way has its own entry, which goes with that way alone, once the file is written
  (`Store::remove_way`). An app from before there were `routes` clears the entries of the others at its start,
  as it takes them for left over: this app then has "Pair again" for those. One from after that clears
  at its start what an older one dropped. The way over the account has no secret.
- The list in the settings ("Routes", `ways_list.rs`, `routes_view.rs`) is upstream's
  `EnvironmentRoutesList`: the order by drag or by a button, what is in use, what the machine does not take,
  and removal, which is not offered for the last way. Without ways of its own the machine is one of the
  account from then on and goes with the sign-in. Upstream makes a new connection after each change; here the
  one that is there stays while its way does. What is put first is then tried beside it, the way over the
  account too.
- A pairing at the address of a known way renews the token of that way alone. At a new address it takes the
  place of one after a question, which names it (`routes::gives_way`): the one at which "Pair again" was
  pressed, else that over SSH for one over SSH, else the first own one. What the question named is what the
  store replaces (`Store::save_for`), and nothing where that is gone by then.
- Trust for shared pull requests is held against all saved addresses of a machine, sorted, as upstream's
  `pullRequestRoutingConnectionKey`: another order keeps it. `Store::write` forgets it before it writes another
  set of addresses, so an address that comes back does not bring it back.
- An order that waits for the file is shown over what is read meanwhile (`State::keep_wished_order`), so that
  the next press goes on from it. A screen whose way another copy of the app took away goes over to what is
  left once the file is read again (`App::follow_saved`).
- One way over SSH for each machine: `ssh.json` and all that the app holds for SSH go by the machine. Upstream
  can have several. It ends when no way over SSH is left (`App::keeps_ssh`).
- "Add route" (`add_way.rs`) is upstream's `AddEnvironmentDialog` with a `targetEnvironment`, on the pairing
  page. What answers has to say that it is this machine before the one-time code is sent, over SSH before a
  code is even asked for (upstream asks for the code first there). `Store::add_way` only ever adds: no other
  way gives its place, which server is shown does not change, and a token that could not be kept in the file
  is taken out of the Keychain again, so there is no "Save again" for it. The screen of the machine stays; its
  client is told of the way with the token that was just given (`App::begin_added_way`), so the Keychain is
  not asked. An answer that comes after the page was left is kept all the same, unless the machine was
  removed. Different from upstream: an address that the machine has already is refused in words, before the
  code is used. There a second pairing renews that way's token; here that is "Pair again" at the way, which
  is offered when its token is refused or gone. This computer's own server has no list and no "Add route".
  The page does one thing at a time, as the dialog: while one way is being added the others cannot be begun.
- An attempt over SSH whose page is left is given up until its code is asked for (`OneCode` in `app/ssh.rs`);
  from then on it goes on and is kept (`registerSshConnection` in upstream's `onboarding.ts`, which goes on from
  the start). A question that nobody sees the page of any more is so not asked. Until that one has ended, the
  same machine is not added over SSH again: that would use a second code.
- **"Your machines over SSH"** in Environments (`app/ssh_many.rs`, talia's own) connects several hosts, one after
  the other, as "Connect over SSH…" does each. The list has the names of `~/.ssh/config` that are not here yet, not
  those of `known_hosts`; none is ticked beforehand, none is tried again by itself. The next begins once the one before
  is saved, so a machine that comes again under another name is refused before a second code is used; when one cannot
  be saved, the rest does not begin: the next would most likely not be saved either, and uses up its code. "was in T3 Code" marks what the plain
  `saved-environments.json` of its desktop app names (`client/src/ssh/many.rs`). That file is from before June 2026:
  newer versions keep their machines encrypted, together with the tokens, and that is not opened. A machine that was
  added there since is in the list only when the settings of `ssh` name it, and without the mark.
- SSH may ask for a password, so where another way comes before it the connection over SSH is made only
  once it is needed (`App::ssh_when_needed`): the machine has been away for 3 s, or 10 s where a way comes after
  SSH or Talia Connect is among the ways, which are waited for (at the start the sign-in is read first), and the
  time that the computer slept does not count; or SSH was put first, also after a failed try, as `reorderRoutes` in upstream's
  `registry.ts` makes a new connection. One that failed is else tried once more after the machine was reached in
  between. One that ends waits in the same way. "Connect" on the row makes it at once.
- While any other way carries the machine, also Talia Connect behind SSH, SSH is not begun. Upstream's
  `checkBetterRoutes` (`supervisor.ts`) goes over only to a route that says "ready", and `checkRoute` in
  `driver.ts` says "unchecked" of SSH. Only when it connects does upstream begin SSH before Connect; here Connect
  gets its 10 s first. Another copy of the app may have taken the way over SSH or the machine away, and this one
  hears of that only when it reads the file: so it does that before each `ssh` for a saved machine
  (`App::ssh_was_taken_away`), and nothing asks for a password that nobody needs.
- Whoever answers can claim to be a saved machine, so "Add environment" asks also where nothing goes for it: a
  machine known over Talia Connect alone gets the address or SSH beside that, and the question says so. The
  made-up addresses (`.invalid`) are never shown (`ssh_view::name_of_way`).
- It comes by a press alone, as upstream, and not to this computer's own server. It goes alone: at the end of
  the sign-in (`Store::remove_left`), and when the account does not list the machine any more
  (`Store::leave_account`, which takes a machine without another way with it), which a second list has to say, asked for after the first: another running
  app may have linked it in between. "Remove…" takes the machine with all its ways.
- An own way that cannot be begun here (the Keychain does not give its token, or no port can be listened on
  for SSH's door) keeps its place among the ways as one that only says why (`Route::shut`, upstream's
  `credentialMissingError`), so the client begins with what remains. `Main::told` has the reason for the
  row in the settings. `App::begin_own_ways` begins it later and asks the Keychain once more,
  which may ask the person each time. So a refusal is followed by another question only at a press ("Try
  again", "Reconnect", "Retry now", or "Connect" of SSH). Where only a port was missing, it is asked
  without one when SSH is up, once (`ssh_mends_own_way`). A machine that is added again brings a new token,
  and is not asked for the old one. Where there is no token to ask for, the row has "Pair again" instead.
  When the way over the account goes, that machine has none it can use: it stays with its screen, its pairing
  and the reason (`State::Blocked`), as one that is away. Without a way over the account a machine whose
  token is not given has no client at the start, as before.
- One refusal of the Keychain is not followed by a question for each machine (`Store::open_unasked`) nor for
  each way (`Store::open_ways`); those that need no token of its are connected all the same.
- The copy on the disk is named by the token. Without one the copy that is there is used (`Place::new`).
  After another own way has become the first, the next start has no copy to show until it is connected.
- SSH that does not get there (away from home) is no such case: the door is open and leads nowhere, so the
  client is there and the account is the next way.
- The way that worked last is tried first at the next start (`rememberConnectedRoute`, `attemptPlan`), which saves
  the half second that the others get before it, for example away from home. The ones before it are then looked at at
  once. It is `way.json` in the folder of the copy (`offline/disk.rs`), and not in `sessions.json`: losing it costs that
  half second, so a new pairing of the first own way may forget it. SSH is not begun by it:
  upstream begins SSH at once at the start when it was the last to work, here it waits until it is needed, as it may
  ask for a password.
- Another order forgets the way that worked last, also while the app is connected (`reorderRoutes`): it is what the
  person wants from then on.
- Upstream's look at the better ways leaves out Talia Connect, which cannot be asked before it is tried (`unchecked`).
  Where it comes first and was away for a moment, upstream begins with the address behind it, remembers that one, and
  stays there over every start until it breaks or the order is changed. Here a look tries Talia Connect too
  (`Worker::try_account`), at the pace of the others: every second minute in use, up to half an hour when hidden or
  refused, at once with "Retry now". Each try asks the account service and can take most of a minute. So it is made only
  after a look that found no other better way, runs beside the later looks and holds nothing back, and there are at least
  5 s between two (`ACCOUNT_GAP`), however often somebody presses or the network changes. After a look that the clock
  makes it begins 3 to 20 s later (`SPREAD`), as after an outage all apps began to count at the same moment. The window
  that is seen again hurries the others and not this one.
  - The Keychain may ask the person each time. Once it refused something for the account or this device's key, no look
    goes where it would be asked again (`Machine::waits_for_a_press`; the addresses the machine told too, where the
    account opens them), until "Retry now", a new order of the routes or a new sign-in. To show the machine again, or
    that it can be reached again, is no such press (`Action::Reach`): it wakes the connection, but not where every way
    would ask the Keychain again. Of the sessions for an outage only an error of the Keychain itself counts, not one of
    the file. That is noted where the read is
    made (`connect/reads.rs`), as the dialog can stand there for longer than a try has time. While it does, no other try
    begins, and who waited behind it or has given up does not ask once more.
  - Where it breaks again within ten minutes of the last break or of being gone over to again, nothing goes over to it by
    itself for five minutes, and for twice as long with each further break, up to half an hour, also when it held for a
    while each time (`BROKE_AGAIN`): each break costs what was under way. "Retry now" and a new order take that back.
    What is tried without a connection keeps its order: there it may be the only one that works, and only a connection
    that ended within 30 s puts it behind the others, as any way.
- **Addresses a machine tells itself** ("found automatically", `routes/found.rs`, `client/found.rs`; upstream's
  `mergeLearnedRoutes`). The configuration of a connected server names its home network and Tailscale. While it is
  reached over the account these become ways, each behind the others of its kind and before what is farther. One that
  is told no longer goes, also over a paired HTTPS way; for what is told over SSH see "Reached over SSH" below. They are no saved ways: the client alone
  puts them between those the app tells of, the app only shows them, and they are in no question of who is trusted
  with pull requests (upstream leaves them out there too).
  - **What a machine tells counts only over a connection that nobody in between can change** (`Route::is_sure`): over the
    account's own way, HTTPS, and a found plain address of Tailscale's, which is held to its interface. Over any other
    plain HTTP, a found one at home or one that was paired by hand (also with a number of Tailscale's, as that one is
    not held to the interface), no address comes and none goes.
  - Over a connection where it does not count the app does not get to see the list either (`Worker::hear_addresses`), so
    it offers in a link, on the network page and to another machine only the address that it reaches the machine at.
    The network page says that the others are shown over another way (`network::withheld`).
    A connection to this computer itself and one over SSH are as good as an encrypted one here
    (`Keys::is_plain`, the one test for all of this).
  - Where Talia Connect leads to a machine is told by the machine too (`tunnelHostname` in the state of its link). Each
    answer keeps whether it came over such a way (`LinkState::heard`); if not, the address is offered in a link, as the
    MCP URL and to an app only where the account lists the machine at the same one. The command `connectCommand` is
    then left out as well, and the usual one stands there. What the machine says of its tunnel (why it is not reached and
    what helps) is shown as it is, over every way.
  - Another machine is told first where this app reaches a machine now, then where it is saved and where the account has
    it (`App::link_urls`).
  - The `found.json` of an app from before has no `sure`. Of what is in it only the plain addresses at home stay, with the
    order and the yes; the first start takes the others off the disk, and the machine tells them again over the account.
    In `direct.json` each entry has `sure`, and the same holds for one without it (`Store::settle`): the person pairs
    the others once more. What stays from before is behind the account until the machine's list was heard over that
    (`FoundWays::from_before`, `Ways::doubts`): the app is over the account once, drops what the list does not name, of
    `direct.json` too, and goes back to the address at home. A list without any address takes nothing away, and while the
    tunnel is off the address at home is used, with a try of the account beside it at growing pauses, at most every 30
    minutes. An app from before that writes these files drops the mark, so after going back and forth the
    same happens again. The file says `checked` once nothing is in doubt; one with `sure` and without it is from a
    version in between, which kept the addresses at home, and is looked at the same way. "Pair directly" with one that is
    in doubt works and does not end the doubt (`Ways::is_in_doubt`): the next list over the account says whether it stays.
    Only a plain one at home can be in doubt: an HTTPS or Tailscale one beside it was heard over a sure way.
  - Each has a session of its own, bound to this device's key (`Machine::at`): first the address must say that it is
    that machine, then the account is asked for a code, and the code is changed for a session at that address.
    Upstream has one session for all addresses. So a renewal asks the account once more, and "Authorized clients" has
    a row for each address that was used.
  - An address with a paired token of its own goes before a found one. A paired token is sent to no address but its
    own. Upstream sends it to learned addresses, over plain HTTP only where it was paired so. What a machine without
    the way over the account learns is below ("Paired by its address").
  - They are in `found.json` beside `way.json`, with the saved address of the account's way. Without that way among the
    ways they are not used, and they stay in the file: the app may tell of the account late, and an address that was
    dropped for that would come back only after the next connection over the account.
  - **Different from upstream on purpose: the person is asked before an address that nothing encrypts is used**, once
    for each machine (`Found::asks`, `client/found.rs`, `store/unencrypted.rs`; `app/unencrypted.rs`). Until the yes it
    is shown and not used: whoever is there is asked who it is, and no code, proof or session is sent. Asked are plain
    HTTP addresses at home. HTTPS and Tailscale go unasked, and so does an address that the person paired by hand,
    which is no yes for a found one.
    - At home are the private numbers (RFC 1918, `fc00::/7`) and the link-local ones (`169.254.0.0/16`, `fe80::/10`).
      Any other number over plain HTTP is never used by itself, never asked about and not in the list, `100.64.0.0/10`
      included where the machine does not tell it as Tailscale's. A person can pair it by hand.
    - What counts is where the connection really goes (`Trust::over` in `transport.rs`), not what a name says. A name is
      resolved for each connection, and called only when all its numbers are at home, at just these numbers. One that
      was at home and leads outside now is used no longer, whatever the yes says. The question stands at a name only
      once the machine answered there at home.
    - A plain address of Tailscale (`100.64.0.0/10` that the machine tells as Tailscale's, its own IPv6 numbers,
      `*.ts.net`) is called only at a number of Tailscale's, and used only when the connection leaves by Tailscale's
      own interface, which is looked at before anything is sent (`tailscales_interface`). A number of these ranges at this
      computer's end is no proof: any network can give one out, and WARP and providers do. The interface that has it
      must lead to one other end alone, and be named `tailscale…` or have a number of `fd7a:115c:a1e0::/48` beside (on
      a Mac it is some `utun`), and no other interface may have the same number. In doubt such an address is not used,
      and there is no question: also where a router alone has Tailscale, or it runs without an interface.
    - Linux may send by another interface than the one whose number the connection has. Seen over IPv6: from the
      beginning, where the ordinary interface has only a link-local number and Tailscale's route is missing, and in the
      middle, when Tailscale goes off and an ordinary route leads to that number. So there the connection is held to the
      interface that was found (`hold_to`, `SO_BINDTODEVICE`), before anything is sent; if that fails, it is not used.
      A normal user may do that since Linux 5.7; on an older one a plain address of Tailscale is never used by itself.
      A Mac is not held, by Apple's published source (xnu), which was read and not tried on a Mac. It takes a number only
      from the interface it sends by (`ip6_select_src_strong_end`). Once the number is gone, the connection sends nothing
      more (`tcp_output.c`). Where the number stays and its route goes, each packet is sent by the interface that has the
      number all the same: `in_selectsrcif` for IPv4, `selectroute` for IPv6. One exception for IPv4: where the Mac
      forwards for others (`ipforwarding`, as with Internet Sharing) and the machine's number is directly on an ordinary
      link, which takes an ordinary network in `100.64.0.0/10`, it leaves by that link.
    - The yes is of the machine's id and this device, in `unencrypted.json`, for all such addresses that it tells later.
      "Stop using it" takes it back: everything that goes there ends at once, also forwarded ports and pages, which
      hold on to the address they began at, and nothing that waits is sent there any more (`Yes` in
      `connect/machine.rs`, which each such address has). "Remove…" forgets it, as does the end of the
      sign-in for a machine that goes with it. Another running copy of the app hears of an answer at its next start.
    - One message for each machine leads to the question, ever, and only when the machine answers there and the address
      would come before the way in use.
  - What the yes means: over plain HTTP somebody in between can read everything, change it, and send commands with this
    device's rights for as long as they are in between. Whoever only knows the machine's id, which is public, can
    pretend to be the machine: the id is no proof of it. Somebody who can reach the machine passes the rest on to it.
    The session is of no use to them afterwards, as each request is signed with the key. Upstream has the same gap, and
    does not ask.
  - A session that was opened at such an address may live up to 60 minutes after the machine was unlinked from the
    account: the machine ends it by its time.
  - At most 16 different addresses of a machine are taken (`MOST`).
  - Where the person put Talia Connect before another way, they stand behind it: whoever wants the account first gets
    it first. Upstream puts them before it all the same.
  - The person can put them in any place among the saved ones, as upstream. The saved servers keep the order of the
    saved ways alone, so an app from before reads them as it did; the order of all is in `found.json` (`FoundWays::order`),
    which the client keeps (`Action::NewOrder`). Where the two do not agree (another copy of the app changed the saved
    ones), each found way stays next to the one it was put behind (`FoundWays::beside`). One that is not told for a while
    gets its place back. The order goes with the copy of the server on the disk, after which they stand as new ones do.
  - Where the order was changed by an app from before, and the token of a way behind Talia Connect is not read yet
    (a question of the Keychain is open), the client does not know that way, takes Talia Connect for the last, and has
    the found ones before it for that long. After a move with this version the order of all says where the known ones go.
  - **"Pair directly"** (`pairDirectlyConnection`; `Machine::pairs`, `client/direct.rs`, `store/direct.rs`): the machine
    gives a code over the connection that is up, good for this device's key alone, and at the address a session for it.
    That session is renewed there by the machine itself, with the key, so the address goes on working while the account
    service does not answer. talia's server needed nothing for it. It is offered as upstream does: while the way in use
    is opened by the account, on a machine that says `accessTokenRenewal` and `sessionKeyPairing`.
    - The address must say that it is the machine before a code is asked for (upstream asks first). The code goes to
      that address alone, and is taken back when it did not come to a session. A plain address at home needs the
      person's yes for the pairing and for every use after it, as any other.
    - The token is in `direct.json`, which only its owner can read, also on a Mac: it opens nothing without the key,
      which is in the Keychain there. `sessions.json` is not touched, and an app from before does not see any of it.
      What is not ours to read there counts as nothing, also the file of a later version after going back: the next
      write replaces it, and the person pairs once more. It is not set aside, as that would be a token that outlives
      the sign-out. When the system does not give the content, nothing is written in its place; with the last way over
      the account the file goes all the same.
    - They came over the account and go with it: when the person signs out, signs in anew, or takes the machine's
      Talia Connect way away by hand (there upstream keeps them; here the question says so). A machine that was taken
      out of the account keeps the way over it, which does not work, as long as an address is paired directly. Neither
      signing out nor taking one away tells the machine: it lists the device under "Sharing & access" until its owner
      removes it there, as in upstream. The code of a pairing that is taken away while it is under way goes back, over
      the connection that is up. A session that was made in that moment stays in the list until its owner removes it or
      it was not used for 30 days, and its token is kept nowhere: nothing but the new address could say which one it is,
      as neither the answer with the token nor the list of clients says it in a way that can be checked, and what an
      address says ends no session.
    - Only the way in use has its session renewed, so a pairing that is not used for 30 days ends at the machine and is
      then refused. And a session that was paired directly can be given `relay:configure` with the switch of Talia
      Connect, which one that the account opened cannot.
    - A session that the machine does not take any more is tried to be renewed once. If that is refused as well, the
      way is shown as "Sign-in refused" with "Pair directly" beside it, or, where the way in use cannot pair, with words
      on what helps, and the others are used. Nothing is forgotten
      because of an answer: over plain HTTP whoever is in between can give it.
    - The connection goes over to the new session as to a better way, without a break (`Route::takes_over`). Another
      running copy of the app hears of a pairing at its next start.
  - **Paired by its address** (`ByKey::asks_there`, `Teaching::learns`, `client/learned.rs`, `store/learned.rs`): such a
    machine's other addresses become ways without the account. For each the machine gives a session of its own, as with
    "Pair directly" but by itself: who is there says that it is the machine; the machine gives a one-time code over the
    connection of the pairing that is up; the code, good for this device's key alone, goes to that address, on the
    connection on which the machine has just said who it is. A code that comes to nothing is taken back.
    - Only over a pairing whose session is bound to this device's key, and only after the machine renewed it in this
      run (`ByKey::teaches`). A plain one, that of a start code, one from before and this computer's own server learn
      nothing; for SSH see below. Neither does a session that may let nobody in (`access:write`).
    - The code asks for the rights that the session of the pairing has, but for `relay:configure`, which a press may
      have given to that one alone. The machine checks it (`may_give`), and needed nothing for any of this. A press on
      the switch of Talia Connect while a learned address is in use gives `relay:configure` to the session of that
      address, as at a paired one: it is the person's own press. At an address at home the person is asked for that link
      anew, as at a paired one; the yes to the address is none to a link (`Keys::protected`).
    - **What the machine tells counts as much as the connection it comes over.** Over HTTPS all of it is taken. Over a paired
      address that nothing encrypts these are taken (`read_in_doubt`): what is at home, after the yes, and what is
      Tailscale's, numbers and `*.ts.net`, over Tailscale's own interface alone, HTTPS as well (`Found::held`, kept with
      the entry). No other HTTPS address; a person can add one by hand. A held one counts as plain for what the app offers
      to others (`Way::is_plain`).
      What stays accepted: a Tailscale address that came over such a connection may be of another device in the same
      tailnet, and it is used until the machine is paired anew.
    - The list counts for the connection it came over. A new one begins with none.
    - The rules for addresses that nothing encrypts are the same: before the yes such an address is asked who it is and
      nothing else. The id is public and no proof, here as there: over HTTPS and Tailscale the address itself is sure, over
      plain HTTP somebody in between can pass the code on, and has nothing of it without the key.
    - They are had ahead of time, all that answer, one after the other: once the paired address is away no code can be had.
      One that does not answer is left alone for two minutes, then longer, up to 30, until the network may be another.
    - The session of an address that is not in use is renewed once a day, that of the pairing too, or it would end after
      30 days while the machine is used at the other one. As in upstream, whose one session is in use at every address.
    - They are in `learned.json`, as `direct.json` (0600, also on a Mac; nothing without the key), with the paired
      address and the digest of the pairing. They go with that address, with the machine, and when it is paired anew, also
      while no client runs; what an app from before paired anew is noticed at the next start. Before a session is asked
      for and before it is written down, the store compares the pairing with the one that is saved now, so a second running
      app that still has the old one changes nothing. `sessions.json` is not touched, and an app from before does not see
      any of it.
    - **Reached over SSH** (`connect/over_ssh.rs`) it is the same, talia's own as well, with these differences:
      - The session inside of SSH is plain, so it never leaves the door. With it the app asks for a code for this device's
        key (`ownKeyThumbprint`, only where the server says `ownKeyPairing`; `talia-auth.md`), and it is used inside of the
        door too: only the finished session, which is worth nothing without the key, goes to the address.
      - What is told there is sure. An address of Tailscale's is `held` to Tailscale's interface all the same, and has
        `sure` beside that. That is said of the address alone. What the machine says **at** it counts by whether it is encrypted:
        at a plain one somebody else may have the number since, so offers and addresses are withheld there as at one that was
        paired by hand, and are back over SSH or HTTPS. A plain address at home still needs the person's yes.
      - Such a way can be removed in the list, as nothing else would keep it away: the address is kept as removed
        (`PutAway` in `learned.json`), no session is asked for it, and "Use again" below the list takes that back. The
        session is ended at the machine when it is next reached over SSH or at another address that was given so (`ends`),
        with the pairing it came of alone: after SSH was paired anew the machine would take the new session for another
        device and end all that this one has.
      - One that the machine does not take any more is not had again at once: it is asked over SSH whether it was over
        (`Job::Ask`). None ends before the one inside of SSH unless a person ended it, so then it counts as removed. Else
        something in between said so, and another one is had, also where an earlier question had no answer: that one may
        have ended it. Where another running app has dealt with the address since, it is as that one left it
        (`Store::put_ended_away`).
      - `ends` and that question wait while the server is an older one (`Learning::gives`), run on the same data again: it
        would take the session for the whole device, and end Talia Connect's approval and all that this one has.
      - What is written about it goes behind what waits to be written (`Writer::row`): "Use again" may still be there.
      - With the way over SSH, or the machine, all of it goes: one of the given sessions ends the one inside of SSH, and
        the server ends the others with it (`GivenOver`, over a door of its own, else at the address). Where none was given,
        one is had for that alone. Where nobody is reached, or the app is closed before, they end by themselves, no later
        than thirty days after SSH was set up.
      - Left until then as well: a second session where two running apps each had one for the same address; one that was
        being made when the account took over or the app was closed, or whose answer was lost; one that had to make room;
        and that of a removed address that was not ended before SSH was paired anew.
      - The session inside of SSH lives thirty days and what it gave no longer. Then the person presses "Pair again", as
        before; upstream signs in anew by itself.
      - An app from before drops `given`, `ends`, `removed` and `sure` when it writes that file. The addresses go on, held as in
        doubt, and are not ended from here but with the one inside of SSH.
      - While SSH cannot be begun, `Route::shut_over_ssh` keeps what is needed to use them.
      - An older server is asked for nothing; the row of SSH says to update it, where it tells an address on Tailscale.
      - An address for the devices of the account alone (`account_only`) is not for it: the server tells it to those devices only.
        Where one that was told or given before has become one, its own description says so, and nothing is sent there
        (`Keys::checked`); no session is asked for it, and no hint leads there. The session is kept for when it is open again.
      - Where the Keychain did not give this device's key, no session is asked for and no way that needs the key is looked at
        until the person presses something, as for the account.
    - With an account that has the machine too, nothing is learned this way, as the account opens the addresses. What there is
      stays in use, and goes before the account's. Signing out takes none of it away.
    - **No session is ended from here.** For that the machine's name for it is needed, and nothing says for sure which one it
      is: the list of devices names no key, and another device may be paired in the same moment. A session that is of no
      use any more (paired anew, refused, made room, the answer lost) ends 30 days after its last use, by the machine's
      own rule, or when its owner removes the device. That they do not pile up: one that is told no longer is kept and used on, not forgotten and asked for anew
      when it is back; and at most 32 are asked for of one machine in 30 days, counted in `learned.json` before each
      (`Store::may_learn`). A code that is known to be unused does not count.
    - At most 16. When there are as many and another could be had, one goes: the longest unused of those that were not
      renewed for 30 days, or that the machine tells no longer. The second counts only over a paired address that is
      encrypted.
    - One that the machine refuses is not used again in this run, never ends the tries of the paired address
      (`Class::Ended`), and stays on the disk until there is another one.
    - "Authorized clients" on the machine has a row for each address. Whoever removes one there ends all of this device's.
      There is no button for a single one in the app: it would be learned again, as in upstream.
    - A machine that is switched off has no client, so nobody calls its addresses; what was under way is given up.
- `checkHttpOrigin` is no
  check of a pairing link: upstream asks by it whether the HTTP address still answers after an upload or a picture failed.

### A machine that is switched off (`store/switched_off.rs`, `app/switched_off.rs`)

- `switched-off.json` beside the saved servers has their ids. It is read and written under the lock of the store, one id
  at a time, so two running apps do not undo each other. The other one hears of it when it next reads its machines, and
  then lets go too. An app that does not know the file connects; one that cannot read it counts all as on.
- **One gate:** every connection goes through `App::connected`, which refuses one that is off. SSH asks too, before it
  signs in and when a sign-in that was under way is done. So a new way to a machine needs nothing for this, as long as
  it connects there.
- **Off lets go of the screen** as a sign-out does: drafts and changes that wait stay on the disk and go out when it is
  on again, its tabs close, and what is only on the screen is asked about first (`lost_with_screen`). Nothing is put
  aside in memory, so a restart in between makes no difference.
- **What switches it on:** its switch, and a person who pairs it, adds it by hand or adds a route to it. Not the list of
  the account, not a thread that leads there, and not the answer to a request from before the press (`off_since`): its
  pairing is saved, and waits. A save writes "on" only for one that a person has just added (`on_again`), so a renewed
  session undoes neither a press that the store has not heard of yet (`going_off`) nor the press in another running app.
- Signing out forgets a machine that is known over the account alone, and its flag: signed in again it is on. One with its
  own pairing stays off. Both as upstream.
- **Over SSH only the connection ends**, unlike upstream, whose "Disconnect" stops the server there: its agents may be at
  work, and other devices connected to it. "Remove" stops it, as before.
- This computer's own server has no switch, as upstream's has none, and an entry for it in the file does nothing.
- With none on there is no window to have the settings in, so the pairing screen offers to switch each on.

### The version of a machine in its row (`updates_view::in_row`)

- A machine that is behind has its version after its address, and "Update" in its row: it updates that machine alone.
  Its press runs on that machine's screen (`pane_view::own_machine`), which need not be the shown one. How it goes, and
  why it failed, stands under the row.
- The server that this app replaces with itself has no "Update" there: it comes with the app.
- While a server restarts for its update the row says "Restarting", and neither the failure nor "Pair again".
- The question before a desktop app restarts is drawn for whichever machine asks it.
- "Version" on "Sharing & access" is the row of the About page.

### The menu and the permissions of a machine's row (`app/machine_menu.rs`, `machine_menu_view.rs`)

- "…" has the machine's sign and "Copy MCP URL". "Rename…", "Remove…" and the pin stay buttons of the row, where the
  web app has them in the menu.
- What the session may do at a machine is read when its menu or "Permissions" is opened, and again after a new
  connection. The page "Sharing & access" reads its own, and forgets it when it closes.
- The menu is drawn over the window, only while the page is open: the row has the button alone.

### Linking a machine (`connect/link.rs`)

The service gives a challenge, the machine signs it, the service makes the tunnel, the machine takes
it. The requests to the machine go through the `Keys` of the server whose page was pressed, which
check on every connection that it is that one.

- It runs on the account's thread and not on the server's: closing the page or going to another
  machine ends nothing. Requests to the machine need the server's connection (`Keys`), so one that
  is lost is waited for, 30 seconds at most, before the link is handed over and before the machine
  is asked whether it has it. After that the link is taken back, as it is at once when the server
  was taken out of the app or paired anew: the old connection does not come back. The row goes over
  to the new one (`State::take_over`) and hears the end. An app that closes waits for it only as
  long as for a word to the sign-in service (`asides`), so that it never takes the time that a
  token's renewal needs. A link cut off there may leave the machine in the list of the account; the
  next press replaces it.
- All of a new link goes to the machine over one protected way (`Keys::protected`): `https`, this
  computer (SSH ends here too), Talia Connect, or a plain address for as long as the connection is held to
  Tailscale's interface. The one in use is first, then the others in their order, and the first whose sign-in
  may link the machine is taken, whichever the app is connected over.
- Where there is none, the press sends nothing and the row asks (`Told::Unencrypted`), in the words that an
  address found at home has. "Use it" is a yes for that one link and for the address that was asked about: it is not
  kept, the row asks again when the app goes over another plain one by then, and the yes to use a found address does
  not count for it. Nor does a yes count for a number of Tailscale's: when the connection cannot be
  held to Tailscale, the row says that the machine did not answer over it. All ways are asked at once who is
  there and how the link stands, and the search ends after 8 s, also when one of them
  stops answering in between. The question comes with the press, as only a try says whether a way answers and what its
  sign-in may do. The setup after a sign-in leads to the settings for it. Upstream does not ask.
- Ending a link and asking how it stands go over the way in use, as before. The app renews no link: a new
  one is always a press on the switch.
- The proof has to name the machine that was pressed before the service gets it. Should the service
  name another one all the same, the link of that one is taken back.
- What the service has given is handed to the machine or taken back: also after signing out in between
  (with the token it was made with), and when the service did not say whether it made one. A machine
  that did not answer is asked whether it has the link; one that has it and reports a trouble keeps it.
- One press for a machine at a time, by its id, over all windows (`Inner::switching`).
- Off is the machine first, then the service, as upstream. It needs no sign-in; the account then goes
  on listing the machine, and the notice says so. The machine answers when its tunnel is closed. If
  that was the way there, the answer is lost, or Cloudflare gives a 502 or 530 instead. And its own 500
  says that the tunnel does not close, where the service can cut it off. So after everything but a 4xx
  the service is told. Then the machine is asked once more, and only if it says so is the tunnel said
  to be closed; if it cannot be asked, the machine counts as unlinked, with that said. A machine that was
  reached over that tunnel and has a way of its own is asked over that one, if it is there within 10 s. That nobody is
  led to it any more is only said of one that was read to be this account's; of one that was not read,
  the service's `ok` says whether this account had it, and if not, it may be in another.
- A machine that did not answer may still hold the link for 20 seconds (`WAITS` in the server's
  `client.rs`), so "not linked" counts only after 25 (`HOLDS`).
- What failed leaves the row when the machine stands otherwise. That the account may still list it
  (`Failure::listed`) stays until the next press, until the machine is linked again, or until the
  account's list has come and it is not in it (`Failure::unlisted`); then only why it was not linked is
  left. After every press that list is asked for anew (`State::unlisted`), so that the page of the
  account is right too.
- A machine that is linked with another service (`relayUrl`; a server of T3 Code with T3's own) has no
  switch, and the row says so: either way of it would end that link.
- "Publish agent activity" ends with the link. Upstream makes a link without a tunnel instead when that
  is on. Only T3's phone app shows it, and it does not know talia's service.
- Where the account has to be tidied up by hand, as when it is full, the row has a button to the
  account's page in the settings, which has the machines and "Deregister" (`Row::in_account`).
- The row never says "off" of a tunnel that may be open: not read yet, not readable, no connection and
  an older server are no switch that is off, and a change under way shows as on. After a press the row
  keeps the last step until the machine has said how it stands. Unlike upstream, somebody who is not
  signed in sees that it is on and can turn it off.
- Another account's machine: linking is refused before the service is asked, turning it off closes
  the tunnel and tells the service nothing.
- Without a server's program for the tunnel: talia's server finds or gets it by itself. A server of
  T3 Code that lacks it refuses the link and says so; upstream's question and download
  (`cloud.installRelayClient`) are not built.
- Compared with upstream by `tests/upstream/connect_switch.mjs`: how a link state is read, the row's
  sentences, the bodies of the requests.

#### The right to it

Different from upstream on purpose. A paired sign-in has no `relay:configure`, so upstream's switch works at the
desktop app's own server alone and is dead or missing everywhere else. Here it works for each machine that the app
is paired with: talia's server gives the right to the session that asks ("The right to link a machine" in
`talia-auth.md`), and the app asks only as a part of a press. The server decides; `connectRight` in the
link state says beforehand whether it would.

- However the machine was paired: with the printed link, `talia pair`, over SSH or with a link that has a name.
- The right is for this app alone. "Configure relay (admin)" stays in the dialog for a new link, as only the
  server knows where the right came from; when it refuses, the dialog says why.
- Everything else has no switch but the command to run there, with a button to copy it: an older server, a
  sign-in over the account, one for less, one that `talia auth session issue` made. That last one may do as much
  as a paired one, but it is no sign-in of the app's kind; the row says to pair the machine again.
- The command is what the server says it is (`connectCommand`), else the usual place with what to do when it is
  not there. While it stands on the page or in the setup, the machine is asked every 5 s and not every 30, so
  that the switch comes by itself once it was run.
- The words say where to run it: "this computer" is the server that the setup names so (`App::this_computer`),
  any other goes by the name it has in the app. Where the app has a way there over SSH it is one line for this
  computer, `ssh -t <host> '<command>'`, with the user and the port that stood in the form when the person added it
  and nothing that `ssh` looked up (`Target::runs`).

### The setup after a sign-in (`app/connect_setup.rs`, `connect_setup_view.rs`)

- Upstream's `ConnectOnboardingDialog.tsx`. It opens when this run saw nobody signed in and then
  somebody; whoever is signed in at the start is not asked. "Don't show this again" is kept per account
  under the web app's key, and not when the sign-in ends under the open dialog. On an empty first screen
  the request is dropped, as the account's machines come there by themselves.
- It links the server on this computer (`App::this_computer`) that it named when it opened, whichever is
  shown, and only by "Continue". It ends no link, and does not offer a server that is linked to another
  account, but says where that link is ended (upstream offers it, and its server refuses). The state
  of the link is asked for as on Sharing & access (`want_connect_state`); what a press does, its steps and
  its failures are the switch's own.
- Approval of new devices is off unless it is ticked. It is saved first, and nothing is linked until the
  server has confirmed it. The row is missing for a server that does not know the setting; upstream shows it.
- Where nothing can be linked (no permission, the organization's policy, an old server, another account
  service) the first step is left out as upstream does it, and the second says why, which upstream does not.
  Without a server on this computer nothing is said.
- It comes by itself, so it waits: for a second without a key or a movement of the pointer, until no menu,
  list or dialog is open and the field with the keyboard is empty (a terminal and a password count as
  full, and so do a web page and a phone's screen while they have the keyboard: on a Mac the app does not
  hear a page's keys), until a press on the switch that led to the sign-in is through, and up to 10 s for the server to
  say how it stands (upstream waits for ever, and nobody would see the other machines). A press counts only
  once what it is on has stood for a double click; "Not now" has the keyboard; a press beside it does nothing.
- Left out: "Publish agent activity", which this app cannot do.
- `DesktopSignInStep.tsx`, upstream's first page, is the last of the welcome here (decided for talia: agents and projects need no account),
  with one button for the browser's page in place of upstream's methods. It is not shown when the welcome is opened from the settings,
  when the policy forbids Talia Connect, or once somebody was signed in during this run. "Skip for now" gives up a sign-in that is
  under way and is kept under the web app's key. A sign-in ends the page once the dialog above is closed; until then it has "Go on".

### Machines that ask to join (`connect/requests.rs`)

`talia connect --for <address>` on a machine asks at the service; the account's app says yes or no.
Anybody who knows the address can ask under any name, so what counts is the code.

- The code is worked out here from the request's id and the machine's key, as the machine does; the
  service's word for it is not taken. A key that
  does not have the thumbprint the request names gives no code, and such a request can only be
  rejected. The yes names the thumbprint, and the service compares it again.
- The service gives the id once the key is fixed, so whoever asks cannot look for a key with a certain
  code. A dishonest service could look for an id (about 2^40 tries).
- What a machine says of itself loses control characters and those that turn or hide text. Of its
  system and version, which the service passes on as they came, only letters, digits and `._+-` are
  kept, and each of its lines is cut at the end and never wraps: no second line can pass for "Seen
  from", which is the service's word.
- The app's part is `app/connect_requests.rs`, the drawing `connect_requests_view.rs`. The question
  opens by "Review" alone. A press carries the request it was drawn for and counts only while the
  list has that one with that code, and not within a double click of when the question or the rows
  came or moved. "Not now" has the keyboard.
- Closing the message, "Not now", Escape and "Reject" silence it for a day, kept per account in
  `preferences.json`. "Talia Connect join requests" in the settings ends it for good. The rows on the
  account's page stand all the same.
- With no server yet there is no screen for a message: the rows stand on the first screen, beside
  the pairing link and below its fields, and the page scrolls, so that ten requests do not push those
  away. While they stand there, and in the frame after, Rune does not hand on the keyboard (`requests_stood`): from the
  button of a request that is gone it would go to another one's "Add machine".
- The rows scroll under a resting pointer, so the first screen too tells `Presses` where that is. A press
  on "Add machine" counts only while the code is wholly on the window, and a key only while the whole
  row is; else the row is scrolled there. The keyboard coming into a row shows all of it, and coming into
  a pairing field that field: by itself Rune scrolls to a button alone, and to a field not at all.
- A yes whose answer was lost, or that was perhaps never sent, is not called a failure as upstream does: the notice says that the machine
  may have been added, and the list is asked for anew.
- A list that comes while a yes or no is on its way is not taken, and asked for again after the answer: the service may already have
  done it, and a machine that it turned away would pass for one that was let in, which the account's machines are asked for.
- Asked every 10 seconds while the rows or the question show or a machine that was let in is
  awaited, else every minute, and only while the window is visible.

## An app of an MCP server in the answer

`client/src/mcp_frame.rs` is the web's host (`mcpApps/host.ts`) ported message by message and held
against it under Node (`tests/upstream/mcp_frame.mjs`); `app/src/app/mcp_frame.rs` does what it asks.
The document runs in the web engine of the computer the app is on (`web_engine/mcp.rs`), after its
call's row, when it comes on screen; six run at most, and "Show app" runs one by hand. Nothing of it
runs on the server, and there is no other way: without an engine the row says what is missing.

- The server gives the document as it does to the web app's frame (`assets.createUrl` with
  `renderIntent: "mcp-app"`), so any server that shows apps in the web does here. `media_relay.rs`
  gives it to the engine alone, with the sandbox of that frame as its policy: its origin is its own.
- There is no frame around it. `web_engine/app.js` runs first and stands as its parent. What it sends
  starts with a secret that the app cannot read, then what it is, then JSON (the app may have changed how objects
  become JSON), so a press, Escape and an unused scroll are the
  script's word. A frame in the app says nothing. What the app hears is one string that is parsed.
- A second document in the page (the app went elsewhere) closes the app, as in the web: the script says so,
  and the engine, as the other document may be one that runs no scripts.
- 600 messages or 8 MiB between two looks end an app, also of those that are not listened to.
- A server that names no proof for the document has no bridge in it: the app is not run, and the words are
  those of the web.

A tool that does not say it only reads, a message and a file to save wait for "Allow" under the
app, in room the app cannot draw in. While one waits the app keeps its height; a question takes no
press for 600 ms after it appears or moves; a long one is shown whole before it can be allowed.
One "Allow" saves five files and 25 MB at most. A message is queued, with no records attached,
and the app hears whether the server took it. A link opens only just after a press in the app.
`resources/read` and the context note go to the server without asking, as in the web. In a side
chat both the message and the note are the side chat's. An app may ask for full screen just after
a press in it; a question of any app, or anything of its thread or side chat that waits (a secret
too), brings it back, as do Escape, the app's own wish to be closed and another side chat in the
tab. No shortcut acts on what lies behind it. An app with something unanswered is not closed to make room, and one that asks for its document again is stopped.

An app whose server declared `clipboardWrite` may put text on the viewer's clipboard, only just
after a press in it (a mouse release, Return or Space, one write for one press), 200,000 bytes of
UTF-8 at most. The app's promise waits for the window's answer. `document.execCommand("copy")` and
the person's own keys are the engine's, as in the web.

Missing, against the web: no camera, microphone or place whatever the server declared; no reading of the clipboard; an app stops
when its row is gone, and starts afresh; an approval is shown under the
app, not as a dialog. Tried only with a scripted server and a made-up document: no real MCP
server.

## Settings: Browser

The page has the web client's rows that this app can act on: the search engine
and custom URL of the address bar, the link target, and a new tab's size, zoom,
colors and recording frame rate, plus the browser's profiles (make, rename,
default, clear data, remove). The values are kept on this device
(`client/src/browser_settings.rs`); the server learns the profiles, the default
and the frame rate by `preview.reportProfiles`.

- Clear and remove ask every connected server with a browser. A profile leaves
  the list only when all that were asked said yes; one that is not connected is
  named in the question, and its data stays there.
- A closed tab is reopened in its profile. An Incognito one is kept in memory
  only, never in the file of the tabs.
- Import from another browser is not offered: upstream does it in its desktop
  shell, and no server has a call for it.
- "Auto-show floating preview" off: a page floats only by its button, or when
  an agent forces it up.
- The recording of key and mouse presses stays hidden until `PRESSES_RECORDED`
  is set.

## SnapShots: taking the picture

"Take snapshot" in the command palette takes a picture of a window and puts it, with what it
is of (`source`), into the draft of the thread that was in front when it was asked for. On a Mac
and on Linux under Wayland: elsewhere there is no row. On a Mac, asked from inside talia, it is the
window behind; on Linux, as in the web app, it is the window that has the focus, which is then
talia's own (where the desktop lets the person choose, what they choose). The server drops `source` when it saves the file, so
`send::with_sources` puts it back, on every way of sending. A draft on disk keeps it.

- A way of taking it is behind `talia_native_client::snapshot::Desktop`. `mac.rs`: `osascript` (the
  windows of the app in front), `screencapture -l`, `sips` when the picture is larger than the
  window. The Linux ways are below.
- The window picked is checked against upstream's own code (`tests/upstream/snapshot_window.mjs`).
  Asked from inside talia, or with nothing but a sharing mark in front, the app behind is taken.
- What goes to the agent with the picture, the program's name and the window's title, is on the
  tile and whole above the opened picture.
- A message that waits for an upload is taken back, with a notice, when a snapshot arrives, or
  another picture that was added after the press: nothing leaves that was not seen.
- One capture at a time. A picture file that a run left by ending mid-capture is swept at the
  next start.
- A Mac without Screen Recording is asked for it and its settings are opened.
- Settings has a SnapShots page (`snapshot_settings_view.rs`): the switch and its set-up, the global
  shortcut with its recorder, the capture's sound and the flash over the window. Where there is no
  way of taking a picture (anywhere but a Mac and Linux on Wayland) the list of pages has no row for
  it.
- Upstream's default shortcut is both Shift keys, which this app's host cannot hear: ours is
  Control+Shift+2.

- "Include app text in snapshots" (on unless switched off): with Accessibility allowed, `mac_text.rs`
  reads the captured app's window through `osascript` (upstream uses `xa11y`) and `app_text.rs`
  puts `accessibleText` and `accessibility` on the source by upstream's rules, checked against its
  code (`tests/upstream/snapshot_text.mjs`). Without the leave the picture goes alone and a notice
  says why. The text is printed nowhere. A mark on the tile (lines of text, or a picture where
  none goes) shows whether it is there, and a press on it opens the data above the picture; there
  is no hover tooltip. The picture and its tile wait for the reading, at most 5 s. Drawing on the
  picture keeps what was read, as upstream does (its covered words go along), and the opened data
  says so. A password field's value is not read, nor any value where the field cannot say what it
  is. `editable` and `visible` are never sent. An element tree is cut at 40 levels (upstream 512):
  talia reads no JSON deeper than 128.
- The app's icon (64 px, from the lookup) is on the tile.
- "Animate snapshots": the tile comes into the draft scaled and faded in, not when the system asks
  for less motion. Upstream's desktop flies the picture from the captured window across the screen
  to the tile: that overlay is not built.
- A Mac's set-up has "Test capture and continue" (the picture is thrown away), and is opened again
  when the main screen opens, if the app was ended during it. The text can be switched off there,
  to go on without Accessibility.
- "Play Whoosh" and "Play Click" beside the sounds play one without choosing it.

Missing: the flight over the screen, "Copy snapshot", app text on Linux (it says it only has the
picture), bringing a picture back with its `source` when a sent message is rewound.

Not verified: nothing here has taken a picture of a real screen, and the lookup script has not run
against a real window list. No real global shortcut was registered, no sound heard and no flash
seen. A person has to try all of it on a Mac.

The global shortcut: a recorded chord is kept once the system has given it, and a refused one
leaves the one before; it is not taken without Screen Recording; a chord most apps, the terminal
or talia itself use is refused in the recorder; a press into the open recorder does nothing.

What a person must try on a real Mac, in this order:

1. Settings, SnapShots, switch on: "Allow" asks for Screen Recording; after a restart the set-up goes on.
2. The default Control+Shift+2 is taken ("Shortcut saved"), also with talia closed to the menu bar.
3. Press it over another app's window: that window, not talia's, is attached to the open draft.
4. Sound: Whoosh and Click are heard, None is silent.
5. Flash: whether it shows at all (`NSScreenSaverWindowLevel` in JXA), over the right window.
6. Record a chord another app holds: the page says so and the old one still works, also after a restart.
7. With the recorder open, press the current chord: no picture. Esc, then press it: a picture.
8. ⌘C, F5 and ⌘K are refused in the recorder.
9. Switch off, or quit talia: the chord reaches other apps again.
10. On the pairing screen, and with Settings open, the press says where it went or why not.
11. Allow Accessibility; take a picture of a text editor and of Chrome: the opened picture shows their
    words and elements (the frames on the pixels). Which role names `xa11y` would give, and whether
    Chrome and Electron apps show their pages without being asked to, could not be confirmed.
12. The app's icon is on the tile. "Test capture and continue" with and without the leaves.

## SnapShots on Linux: which desktop, Niri, Hyprland

`client/src/snapshot/linux/`, behind the same `Desktop`; Wayland only. `mod.rs` and `take.rs`
tell the desktop and pick the way. `keys.rs`, `kdl.rs`, `edit.rs` and `setup.rs` are the web
app's rules, checked against its own code (`tests/upstream/snapshot_linux.mjs`).

- Niri: the picture is asked for on `NIRI_SOCKET` (25.11 or newer). talia owns
  `dev.talialabs.talia.native.SnapShot` on the session bus; the line in Niri's config calls it.
- Hyprland: `hyprctl` says where the focused window is and `grim` takes that part of the screen,
  with whatever lies over the window. The web app installs a helper of its own instead; talia has
  none, so `grim` must be installed.
- `config.rs` puts the line into Niri's or Hyprland's config, shown first and saved only on
  asking, the old file kept beside it. `app/snapshot_linux.rs` does all of it on a thread.
- D-Bus is `rune-dbus`, which Rune already brings.

Not verified: no real Niri or Hyprland session, no real bus of a desktop, no real config. The
tests stand in a socket, scripts, a temporary home and a `dbus-daemon` of their own.

## SnapShots on Linux: the portal, KDE, GNOME, and the page

- `portal.rs`: `org.freedesktop.portal.Screenshot` takes the window in front where the portal can
  (version 3 with that target); where nothing can, it is asked for its chooser, in place of the
  web app's own picker. The shortcut is the `GlobalShortcuts` portal's; a refused one can be asked
  again. The file the portal hands over is read from the address it gave, at most 32 MiB, and is
  never removed: a copy of each picture may stay where the desktop put it (with the chooser,
  which the web app does not use, too), and the page says so.
- `kde.rs`: KWin gives a picture only to a program a desktop entry names, so "Install helper"
  copies the talia program into the data folder with such an entry; run with `--kde-snapshot` it
  is the helper.
- `gnome.rs` and `client/assets/gnome-extension/`: talia's own extension
  (`snap-shot@talia.talialabs.dev`, adapted from upstream's, MIT), put into the home folder and
  turned on when the person presses for it. GNOME loads it after the next sign-in.
- The page (`snapshot_linux_view.rs`): what the desktop needs, step by step, and in Niri's and
  Hyprland's case the change to the config, shown before it is saved. `act.rs` does the steps.

Missing: the web app's region capture (Windows only there too), KDE's flash and its activation
script, GNOME's animation, choosing another config file.

Not verified: none of GNOME, KDE, a real portal, Niri or Hyprland has been tried. The tests stand
a portal, KWin and the GNOME Shell's extension service in on a `dbus-daemon` of their own.

## Marking a page

One button in the page's bar, "Annotate preview", as the web app's annotation in
its desktop window. The server runs talia's own script
(`talia-preview/data/pick_element.js`, after upstream's `PickPreload.ts`) in an
isolated world of the page: a press selects an element, Shift adds, a second
press takes one away, and each has an outline and a label. The app draws the
rest over the page: the tools (Select, Region, Draw, Erase; V R D E), boxes and
lines, and the panel with the comment, which stands beside what is marked
(`client/src/browser_draw/place.rs`, checked against upstream's own code) and
takes the keyboard as the first thing is chosen. "Add to message" (Return) and
"Send" (⌘Return) ask the page for the selection; the chip, the record
(`client/src/browser_draw/picked.rs`) and a picture cut to what is marked go
into the message. Escape ends it and the page is as before. Where the page is not
the person's (the agent or another viewer holds it), or the server cannot pick,
only boxes and lines are marked, and taking control adds "Select". Where the
page, the control of it or the connection goes, the marking ends and says so; the
comment stays with the tab. Everything the page says is text of an untrusted
page: cut to upstream's limits, file-opening tokens cut out of its addresses, and
only quoted.

The component's name and file and line come from react-grab
(`data/react_grab.js`), which the top frame of a preview tab of this machine, its
network or an opened file runs before its page's scripts; React 19 gives no
location to a hook that came later. It also gives none for a component that calls
no hook, and the location is of the file as the browser loaded it. The first frame
with a file is taken, and the name is of that frame. Seen once with a development
build of React; the test holds the file and line on a made-up tree
(`talia-preview` `tests/it/stream.rs`).

While picking, the page gets nothing of the pointer's presses and moves: the
server asks its script about the point. The page has two seconds to answer, and
picking ends with the hold of the tab.

**In a tab on this computer** (`client/src/browser/marks.rs`, `app/browser/marks.rs`) the app does what the server does
beside the script, and gives the panel the same messages; the panel does not know the difference. The script is in the
page only while it is marked, in a world that the page's scripts do not reach.

- The page is drawn below what the app draws (`Tab::below`), and an element over it takes all presses, the wheel and the keys. On a
  Mac that is `native_view_under`: over a view in its usual place what the app draws is cut out of the page as
  rectangles, and a box or a line would hide what it marks.
- The page hears no wheel: the app scrolls what is under the pointer by a script, but nothing within a frame. What is
  typed does not reach the page.
- WebKit takes a script of the app's for a press of the person's, in each world, for the whole process, and for what the page then does by a
  timer. How long that lasts is the page's to choose. So once one ran the engines refuse what a page may do only after a press (opening tabs, asking for
  files, going to this computer's addresses) until the tab is really pressed again. That holds for all tabs that opened one another, since they share a
  process. What they do not refuse: the page can write to the
  clipboard then, at once or by a timer it sets within about a second (tried in both engines). In T3 Code's own tab a page may do so whenever it has
  the focus (read, not tried). On a Mac `_evaluateJavaScript:…withUserGesture:completionHandler:` would close it (tried), but it does not wait for an
  asynchronous script. What an agent's press opens in such a tab can be refused with it, and
  a press by VoiceOver may be until a key or a button is pressed (not tried).
- One script for the pointer and one for the wheel are under way at a time; what comes meanwhile is taken together.
- However it ends, the page has the keyboard again (`keys_back`).
- The page's zoom by two fingers on a Mac goes back to 1 as the marking begins: the boxes are at the page's own places.
- It needs the WebKit of Safari 17 on a Mac (`:popover-open`, `toWellFormed`); an older one ends the marking as an element is pressed.
- The picture is taken once the page is still, without the outline of what the pointer is over. Where the page answers no script, boxes and lines
  are marked, and only the picture is asked for.
- react-grab runs once, as the marking is added to the message, not before the page's scripts: with React 19 a component that calls no hook
  has its name, and no file and line. It runs among the page's own scripts and stays there until the page goes.

Messages (talia's own): `pick` with `on` or an `op` (submit, erase, rect, style,
look, calm) one way; `picking`, `selection`, `boxed`, `erased`, `picked` back. A
server that does not say `picking` with `many` is called too old.

A chip's card, in the message field and under a sent message
(`app/annotation_card.rs`, `client/browser_draw/card.rs`), shows the picture, the
page, the comment and what was marked, and unfolds every word of the page that
goes to the agent. The web app's popover has no such fold.

Differs from upstream: a box's selection and the styles and selectors of an
element are computed by the script and not by react-grab; the panel is not moved
when only the page scrolls, and is not dragged. The comment can be spoken, with
the dictation of the other fields (`app/dictation/field.rs`): "Send" and "Add to
message" pressed while it records wait for the words, Escape drops the words
first. The dictation keys are the annotation's while its panel is shown and the
keyboard is on the page or in the panel, as the web app's guest takes them.

**Its looks** (`client/src/browser_draw/styles.rs`, `app/src/app/browser_style.rs`,
`browser_style_view.rs`). The sliders button of the marking's panel unfolds
upstream's controls; each sends one `pick`/`op: style` message, the page's script
sets it on every selected element and keeps what was there, and ending the
picking puts it back. What the controls show and set is checked against
upstream's own panel run under Node (`tests/upstream/browser_styles.mjs`). As
upstream, there is no undo of one change: taking an element out of the selection
restores it. A list that scrolls keeps its bar in sight. Differs: the colour
picker is Rune's, not the system's; a swatch shows the colour its field names and
the page has (upstream's stay black until one is set), a struck circle for none
and "?" for one that cannot be read here (`lab()`); more than 200 changes are said
to be left out; the earlier name of a font is quoted in the record; a component,
function or file name of a picked element is held to one line. As upstream, a
value the page refuses is still listed as a change. An untouched colour
field follows the page (upstream's stays as read). After the first selected
element is taken out, the colours show the next one while the other fields still
show the old one. A typed value is cut at 200, and so is an earlier font name in
the record. In a low pane the looks scroll and the buttons stay. The marking's
panel is 400 wide, not upstream's 360: at 360 the count of elements ran under the
button that unfolds the looks; in a narrower pane the count is cut with an ellipsis.

A marked page that is left ends the marking and is put back, as in the web app, so
that the agent is not held up by a marking nobody sees. Left is: another thread, a
tab in front of it, a pane that is not drawn (another fills the window, or the
window is narrow) and a server put aside. Its socket is closed, which also ends the
person's control, and it is watched again when it is seen again. A page that is
recorded keeps its socket for the movie and is sent `releaseControl`, since our
server never ends control by itself. The typed comment stays with its thread and
tab, and one sentence says that what was marked is gone, for a server put aside on
the one that is shown. The web app drops all of it without a word. Settings or Usage
over the window leave the page as it is. Words still being spoken into the comment
are cancelled with it, and that is said; those of a server that lost the keyboard or
was put aside are written down all the same, and come in a message that holds them
once the field is gone.
What is half typed into a page's prompt, or into a sign-in's name, waits in memory
for the same question of the same tab (kind, the server's id for the dialog, words,
default and page address) and comes back with it; a password is never kept.


## The review guide of a pull request

The Guide tab of a pull request's page (`app/pull_guide.rs`, `pull_guide_view.rs`,
`client/src/pull_guide.rs`), there only when the server's setting "Review guides" is on: asking
for a guide, waiting for it (asked every five seconds, also with another page open), "Open
guide" on the notice that says how the run ended, the tour with the code of its excerpts and
the letters of its notes, "J" and "K", and "Finish review" back to the Summary.

A question of a stop is a button, and so is "Ask about this stop": the words and the two
chips go into the composer of the thread beside, else of a new thread that keeps the guide
beside it (`client::pull_ask::guide_stop`, checked against the web's own code).

Excerpts are diffs (`app/pull_guide_lines.rs`, `pull_guide_lines_view.rs`): "+" or a choice of
lines opens a field, for a comment of the review or a question to an agent with the lines quoted
(`client::pull_guide::lines_asked`, checked against the web's own code); it completes `@`, `#`
and `!`. A file of a stop that no excerpt shows unfolds to its diff, with the same.
Unchanged lines around them are read and shown (`pullRequests.diffFileContents`). Each of these
diffs is built in a memo of its own (`apart`): rune-kit caches rows by their place in a diff
alone, so two diffs of one stop would otherwise share entries.

By the width of the tab, as in the web app: below 896 points the list of stops is folded behind
"Stop N of M", from 1440 the notes stand in a column beside, below 480 the keys and a folded
file's note are left out.

Missing, against the web:

- "Write guide" and "Rewrite guide" in the menu of the page's header: the page has no such
  menu. Both are on the Guide tab.
- What differs line by line is in `native-pulls-guide.md`.

## A sign-in that asks in a terminal

`ProviderAuthTerminal.tsx` and the queue of `ProviderAuthenticationSection.tsx`, in the sign-in's dialog
(`app/sign_in/terminal.rs`, `sign_in_terminal_view.rs`); screen, keys and mouse are the other terminals'
(`app/terminal.rs`: `meant`, `Hand`). Input goes one at a time, in parts of 4,096; `outputOffset` counts
UTF-16 units. Unlike the web app: a waiting size still goes after a refused input, and the terminal's two
sentences go when the attempt ends, so that they do not hide the attempt's own. No talia server offered
such a sign-in when this was written: tried with the scripted server only.

## A field that a press opens

Every field a press opens in place takes the keyboard through `app/src/opened.rs`
(Rune's `autofocus` speaks to dialogs alone). A new such field goes through it,
and into `tests/it/opened_fields.rs`.
Rune's `autofocus` says nothing in a dialog that is already open (the settings
are one), and did not reach the voice key's field in its own. The pairing link's
field takes the keyboard unless a link filled it: Return would connect.
The same holds for a field that comes later than its view (a service's model search, with its
list) or in place (custom storage days, only when "Custom" is picked and not for a saved age).
Where a press handler has `tx`, it may ask for the focus itself (a new price row). Gone through
with these on Dec 23: every other field already had the keyboard where the web app gives it,
and the rest (page searches, settings fields) get none there either.
The PDF password field is read-only while it is checked, not disabled, and has the keyboard
after Unlock, as after a wrong password in the web app.

## What is asked before the server is reached

While the first connection to a server is being made, the client library keeps what only asks
(`Call::read`, a fetched file, the session, a folder's branches) and does it once when the
connection opens (`client/src/client/early.rs`). The page stays at loading. At the first failure or
refusal of that connection all of it is answered "Not connected.", so that the page says what is
wrong. A change is refused at once, as ever. A stream that stays (`Follow::always`: the terminal
list, preview events and the like) is never refused: it is kept until a connection opens, also
after failed attempts. For later breaks, every "not reached" answer (a call, the session
question, a fetched file, an ended stream) that arrives in the same turn as the view that connects
is heard before that view (`Main::hear_refused`), or it would count as lost on the new
connection. A terminal that a pane
draws is opened only once its server is connected, and one that was not reached is opened again;
a command that waits for its shell is still refused at once and is not run later by itself.

Not covered: after a later break or a failed first attempt, only the pages with their own reading
again on reconnect do so
(the pages beside the sidebar with their panel, a pull request with its diff and guide, linked
issues, relatives' titles). A page closed while its read was held still gets it sent, and the
answer changes nothing. A "not reached" end of a stream is heard before the values of that stream
that came in the same turn as the new connection, which are then dropped (that takes a connection,
values and a break between two turns).


After a start the list and the opened threads come from the copy on this computer, and every request
made then fails at once. So a new thread's folder (its branches, and the folders of a project of
several) is asked only while connected, and again when the connection is a new one or the project has
changed (`Main::follow_drafts`). The Diff tab, linked issues and relatives' titles that failed are
read again on the next connection. Sent before the folder of a project of several was read, the new
worktrees name no base and the server decides, as in the web app (`planComposerTurn`,
`worktreeLaunchWithoutBaseRef`).

## Workflow runs on an issue and a pull request, a widget's line, old threads brought over

- `client/src/workflows/about.rs`, `app/workflows/about.rs`: `WorkflowRunsAbout.tsx`. The runs of the server whose
  page is open; a press opens the run on the workflows page. Without runs nothing is drawn, not even the room.
- `Kind::SentMessage`: the text an agent sent with `send_to_user` (`client/src/sent_message.rs`, compared with
  `sentMessageFromToolItem`). Only a call that is done and did not fail is one; any other is the tool's row. It draws as
  an answer does (Markdown, links, pictures, skills) and can be cited, by its item since it has no message. It is no
  answer: it ends no turn, has no copy button, fork or reading aloud, and no fold hides it. As in the web app the find in
  the thread does not look in it. Unlike there, an "Insight" in it is a card, as in an answer.
- `Kind::HomeWidget`: the line for a home screen widget an agent saved (`HomeWidgetTimelineRow`). Placing one is
  upstream's phone app only.
- `app/restoring.rs`: `LegacyThreadMigrationToast`, from `legacyThreadMigration` of the lifecycle stream. The web app
  says it of its primary server; here each server's notice is on that server's screen.

Tried with the scripted server only.

## The list of pull requests: where each one stands, and stacks

- `pulls_stack_view::standing` says the first that is so of the web app's words (`PullRequestRow.tsx`). The words on
  checks open the checks, read anew with `pullRequests.detail`.
- `client/src/pull_list_stack.rs` folds the layers of one stack in one group into a row, and is held against upstream's
  `clusterPullRequestStacks` and `chainLinks` (`pull_list.mjs`). The row speaks for its worst layer. A stack unfolds
  by itself once when one of its layers is chosen (`Main::follow_pull_rows`).
- A layer that stands alone in its group has the mark "1/3", under which `pullRequests.stack` is listed; an answer
  stays while it is asked again, and says so when it may be old.

- Until the host answers, the stack comes from the links of this server's threads (`pull_list_stack::saved` and `shown`, held
  against `savedPullRequestStack` and `pullRequestStackView`): the newest link that knows of the pull request decides,
  also that there is no stack.
- The card over a size (`pulls_stack_view::overlays`) says what the lines are of: `pullRequests.changeBreakdown`, asked
  when the pointer comes onto a row's size, and for a folded stack's layers when its card opens. The waits of a card
  over a resting pointer are `app/rest.rs`, shared with the card of a linked issue.

The web app says what a size is made of in three more places, which do not yet: the page of a pull request, the panel
of a thread's pull requests and the card over the one in the details.

## Menus of a right press on what had none

- One small menu (`app/small_menu.rs`, `small_menu_view.rs`): a list of words and acts at the pointer, one of which may have a list beside it. The web app's words and order.
- A picture or video of a message: its full and relative path or address, "Open in file viewer", "Save image" or "Save video", "Copy image". A sent video is only saved.
- The picture in the viewer: the same, "Open original" for an address, and "Save image" asks where. Selected lines of a diff: "Copy". Both are this menu and not Rune's `popup_menu`, which shows nothing on Linux (native menus are there on a Mac and on Windows only); a headless test does not notice that.
- A pull request's number (the list, the page, its code): "Copy link", "Open on GitHub" (or the host's name). A right press on a row of the thread's "Pull requests" opens that row's menu at the pointer.
- A branch's name (the details card, both lists of branches, the new thread's button): "Copy branch name".
- A row that opens a subagent or side chat: "Open in side panel", "Open in main view".
- The microphone while it works: "Stop voice input", "Cancel voice input".
- A workflow file's title: "Copy path", and "Open", "Reveal in …" and "Open with" where the server can.
- A thread that the sidebar's search found: the thread's menu, for that one alone and without "Rename".

## Broadcast mode (Labs)

The switch is on the Labs page (`broadcastMode`, a setting of the device). While it is on, what
looks like a mail address, an IP address, a key, a token or an amount of money is painted over.

- One walk over the finished tree of elements does it (`broadcast_view.rs`, from `lib.rs::view`),
  so no view knows of it. It only paints (`TextHighlight`), so copying, sending, saving and what a
  screen reader is told are unchanged. Rows of long lists, memos and the diff's lines are built
  later: their builders call `broadcast_view::rows`, `shown` or `line`, and a memo's version has
  `broadcast_view::on(app)` in it. A test reads the sources and fails where a
  `virtual_rows`, `memo` or `DiffView` has no such call.
- What is not shown at all (`Mask::Private`) leaves the word "Hidden" in its place
  (`broadcast_view::or_hidden`), which the web app does not: a row with only a dot looked broken. The
  picture of a pairing code keeps its empty place.
- The patterns are in `client/src/broadcast.rs`, compared with the web app's own on made-up texts
  (`client/tests/upstream/broadcast.mjs`). What was found is kept with the text.
- As in the web app: a form field with anything found in it is hidden whole; the message field and
  the code editor only where something is found; fields for codes always; QR codes, the pairing
  link, the names of pairing links and authorized clients are not shown at all, and nothing is
  revoked meanwhile. The window's title is the app's name.
- Not masked, as in the web app: the grid of a terminal (a canvas there), placeholders,
  notifications and the menu bar.

## Calls of the server's own tools (213)

A call of `mcp__t3-code__…`, in any spelling the web app knows, is one sentence in the thread, by
how far it got ("Scheduled a task", "Failed to link PR #12"), with a sign of its own; several in a
row are told as the web app tells them. Where it says "T3", talia says "talia"; names on the wire
stay. `client/src/tool_sentences.rs` picks; the sentences are `client/src/tool_sentences.json`,
which `client/tests/upstream/tool_sentences.mjs` asks of the web app's own code, beside its answers
on 1,469 single calls and 436 groups.

The row of `delegate_task` is left out, and not counted, once the card of the child it made stands
in the same turn (`timeline.rs`).

A tool of another server is said by the title the talia server sends for it ("Schedule task"), and
several in a row by whose they are ("Used Harbour integration"): `client/src/other_tools.rs`. Not
done: the web app shows such a server's own picture where it sends one; here it is the wrench.

## The subagents in the card's "Lineage"

As `ThreadRelationshipsControl.tsx`: those at work with their Stop, then "n previous agents", five at
a time and twelve more (`app/forks/lineage/agents.rs`, `forks_view/lineage.rs`). The rows are those of
the panel "Subagents" (`Main::subagent_lines`), the threads of the list whose parent is this one, and,
as the web app has them and its panel does not, a record's child that is in neither (archived, or at
rest and left out) and the archived threads under this one. The archive is read where a subagent or a
relative is not in the list: once for a connection and for each time a thread leaves the list.
A row of one that the thread has a record of has the hover card of `SubagentTooltipContent`; it is the
glance card's machine with a part of its own, and comes after 200 ms of a resting pointer or of the
keyboard's focus. "Close right panel" puts the whole panel away and keeps its tabs. Unlike the web app:
the card names a branch or folder in one line with no middle cut.

"Lineage actions" (thread-55) is the app's usual menu under "⋯", over the card
(`forks_view::actions_menu`), not a line in it: a line that came up there pushed the helper rows down,
and a press meant for a helper ended the agent session. It is closed when the button leaves the window
(an empty element in it, named by the thread, says so), so it is not up again on coming back. The web
app calls the button "More thread actions"; ours kept its name.

## A long refusal stays on its dialog (226)

Words in a `row()` keep one line and run out of the window; a `col()` wraps them. A line that only
carries words is a column; where a button or an icon stands beside them, the words take
`.wrap().grow(1.0).min_w(0.0)`. `tests/it/dialog_errors.rs` checks it on the checkout dialog.

The pull request list's tools (218) are laid out as the web app's list column does it: the search on a line of its own under 512 points of list, else at least 224 beside the buttons; the buttons (Sort, Filters, Views, provider, refresh, the web's order) go under it and break among themselves. The issues list still has its own, older rule (150 points).

## A usage limit is said once

While a thread stands at a usage limit the strip over the field is the one place that says so, as in
the web app: the run's limit error, Claude's pause notice and the provider's own words of the limit
are left out of the thread (`client/src/thread/limit.rs`, compared with upstream's own
`deriveUsageLimitNoticeRows` in `tests/upstream/limit_rows.mjs`), and there is no "Run failed"
strip. The rows are back once another run executes, and putting the limit's strip away brings none of
them back. Where the strip is narrow its buttons take a second line.

## Four settings of the web app: effort, panel width, machine name, window buttons

"Effort display" draws the composer's effort as bars (`client/src/catalog.rs`, compared with
upstream's `resolveEffortGlyph` in `tests/upstream/effort_bars.mjs`). "Shared panel width" keeps one
width of the right panel for every thread; off, each thread keeps its own (`app/companions.rs`,
`client/src/tabs/kept.rs`). "Rename environment" sends the server's `environmentName`; it is opened
from the machine's row in Settings, "Environments" (`app/rename.rs`,
`rename_view.rs`). "Hide window controls when the sidebar is collapsed" is shown on a Mac only, and
has not been seen on a real Mac window.

Not built: "Environment identification". In the web app it chooses the artwork or the version pill
of a server whose version is a Dev or Nightly one, and nothing else. This app draws neither, and a
talia server is neither, so the row would do nothing.

## The pill over the message field

Refurnish's `ComposerActivityPill`: one line over the field, which opens upward (`app/pill.rs` decides
what it says, `pill_view.rs` draws it, `parts/surface.rs` is the box, `client/doing.rs` reads the turn).
It takes no room, so the field and the conversation do not move; the conversation leaves 40 points free
at its end while a pill stands there.

- It says one thing, the first of these there is: what waits for an answer (below), a notice (below that), what waits for the user in the background (opens by
  itself), the turn at work, what an earlier turn left running, and for 12 seconds after a turn seen
  here what that turn changed. Nothing without a connection. A step is named only once it has gone on
  for 1.5 s; "Waiting on 2 subagents" where nothing else moves.
- After those 12 seconds the pill goes by itself, and its room stays until the next turn
  (`Main::was_told_of_turn`): without it the whole conversation went down by 36 points with nobody at it.
- Open it has the background's lines with Details and Stop, the task list, the step, the commands, the
  changed files and up to four subagents with their state and time. A press beside it closes it.
- Which task list (`client/thread/task_line.rs`, answers in `tests/upstream/composer_tasks.mjs`) is the
  web app's rule, but the list is there only while the pill is: it goes when the turn is over or stopped.
- The conversation leaves out what the pill says (`Main::leave_to_pill`): "Thinking" and the running
  turn's subagents, but for those that failed or need the user. While find is open they are there. The line
  "Working for" stays, by the decision on turns, which refurnish does not have. What the turn does right
  now is the line "Activity" (`Row::Live`, also for its first step), which opens the steps since its last
  words; without a pill, as in a side chat, that line names the step.
- Scrolled up, the pill has a round arrow to the end. "Provider error" keeps its own
  button, above it.
- **What waits for an answer** (`app/pill_asks.rs`, refurnish's `TimelinePendingApprovalRow`,
  `ComposerPendingUserInputPanel`, `useChildThreadQuestion`) stands open in it, also without a
  connection: the approvals and the question of the thread, then those of the threads under it, "1 of
  3" with arrows. The order does not change and the shown one stays until it is answered; only a
  question nobody has begun makes way for an approval. An answer is said for 1.2 s before the next one
  comes. What comes less than 1.5 s after a letter of the message waits closed until typing rests.
  A press of the pointer answers only once the pill has stood still for half a second
  (`pill_view::once_still`), on top of `keys::answers`.
- **Notices** (`app/pill_notices.rs` ranks them as refurnish's `composerPillFace` does, `notices_over_view.rs`
  draws them): one stands in the line with its buttons, all others are in the opened pill, and under them
  the turn. First what the user asked for (the accounts of `/usage-limits`, "Switch to …?", which open by
  themselves), then a reached limit, errors, warnings, what is under way; a fresh session needs nothing and
  only rides along. A machine that is away is one line; its countdown and reason are in the opened pill.
  Their buttons take a press only in a pill that stands still. The goal stays in the field, as it is no
  notice. No "Disconnect server": this app cannot switch a server off without forgetting it.
- **A cut line moves nothing** (`tests/it/line_cut.rs` looks at every frame). On the page of a new thread the
  notice stands over the heading, in room that is free there; only a low pane (`pill_view::OVER_HEADING`) has it
  over the field. Over an approval, a question or a card that is open, it stands above that; without
  room (`AWAY`) it goes to the end of what scrolls, and the line shows the cloud. While the line is cut, whatever would
  send an answer is greyed with the words of Stop and Send (`Main::no_answer_now`); choosing and writing go
  on, but for a choice that would send by itself: that of the only or last question with one choice. Words that
  would decline an approval stay in their field (`Main::message_would_answer_now`). Nothing is queued: an approval kept for minutes could be for something that is over. T3 Code sends
  nothing then either. The cards for a secret, for a link and for a move to another machine wait in the
  same way, and what is typed or chosen in them stays. A greyed button says the reason alone, without its keys
  (`Button::unavailable` of the parts). A side chat says "Reconnecting" in its line "Context from …", and a thread beside a
  workflow's run says it in its bar.
  The answers of a workflow's question wait too: a number still picks one, and it stays picked.
  The conversation leaves as much room at its end as the pill is high while the line is cut, opened too
  (`navigate.rs`, `EndRoom`; the pill says its height by `Main::pill_is_high`). That room comes under what is
  read: the end is let go of (`lent`) and followed again once the line is back. Who has scrolled into it keeps
  it (`kept`) until they scroll away or new words have filled it. With the line there only a notice's line counts,
  which wraps in a narrow pane: an answer is followed over that, and what is opened there closes with a press.
- The conversation has a line for each ("Waits for your approval"), which opens it and answers nothing.
  Other answers than Decline and Approve are in a menu over the window. "Why am I being asked this?"
  reads the server's `fullAccessOverride`.
- The answer to a question has a field of its own, so the message stays a message and is sent while
  the question waits. Words typed for it go under the message when it is answered elsewhere or a choice
  is picked instead. A key pasted into it waits beside
  it as in a message (`Place::answer`). Pictures and files beside an answer (`app/answer_files.rs`) are kept as a
  message's are, under a key of their own for each question, with the message field's code, limits and
  drafts on disk; the limit of 100 counts all questions of a request. They are rows over the answer's
  field, never chips in its words. The answer waits until they are uploaded. They go with a choice too, where the web
  app moves them to the message: agents offer "I'll attach it here" as one. The server puts their paths under
  the choice, and after several as one more; every provider that takes words of one's own takes that, but for a plain
  `select` of a Pi extension, which knows its choice only alone. They go to the message when the question is gone, away when it is dismissed. Those of an
  answer that was sent wait, with its words, for the server's word (`Event::Taken`, `Event::NotAnswered`), not for the card,
  which says that it does not wait any more before it says what was answered. None for a question of choices alone, a
  secret or link card, or a server that does not say `questionAttachments`. Side chats have no pill. A question is a card
  over their field that looks as the opened pill, drawn by the same parts (`ask::Choices`, `head`, `dismiss`), and the
  field is the answer of one's own, with "Next" or the arrow in it (`ask::goes_on`); "Stop" stands beside that, as in the web
  app. An approval is on a card, with the pill's two equally wide answers; on a card of a whole conversation, which is
  wider, they are small and at the right. A subagent that takes no messages has neither: its approval is
  on a card, and the line of its question goes to the thread above, whose pill asks it. A question that is
  open beside its thread or in another pane is asked there only (`Main::is_asked_elsewhere`).

## A quit with a secret on its way (251)

A quit, or a close of the window, sends what stands typed in a secret field of every server's card
and waits for the answers as it waits for unsaved files (`app/file_tools/quit.rs`): at most two
seconds, then the secrets that no server took are named and asked about. A change made while a secret
is unanswered waits behind it, is named with it, and still goes with the settings closed. A card that
is taken down by itself does not send a secret typed in it, which was not finished, and says so. A
secret typed in "Add provider" is named by the question before a quit. A quit the system forces
(`quit` in `app.rs` without the request) waits for nothing.

## One line per finished turn

`timeline::Folds` says how work is folded, from two switches of this device:

- `oneFoldPerTurn` (Settings, Chat, on by default; ours, the web app has no such key): a finished turn
  has one line with the whole time where it began, however often it was steered. What was
  said before a steer folds with the work, unless it was an answer: 120 characters or more and no narration, or a
  question was asked after it (refurnish's `selectRetainedTurnFoldAssistantIds`; `retained` in `turn_fold.rs`,
  compared in `fold_replies.mjs`). A steer that directly follows the closed line goes above it (refurnish).
- With it off, one line for what follows each message ("Worked for", then "Continued for"), as the web
  app has it by default.
- `turnWorkFoldEnabled` in Labs, whichever way the other stands: the next section.

`rows_folded` cuts the items where the first turn begins that is not over (`is_over`, which the segments
use too): one that runs, is held, or is the latest and a stop was asked for in it (refurnish's `interruptedRunIds`). What is before goes through `turn_fold::rows`, what is after through the segments, so such a
turn has the same rows with the setting and without (a test compares the running ones over the web
app's recorded threads). So after Stop every step stays in sight, also the one that was
cut off, until a newer turn begins; a turn that failed or came to a limit folds at once. A turn that was cancelled before it started counts as held only while
no later one has started.

What it does otherwise than Labs, because it is the default and nothing that was in sight may go:
every error (with its label, time and Retry), compaction and wake keeps its row, and so does a subagent
that failed; the line of a turn that failed or came to a limit is the grey "Worked for" of any other, for
its error says the rest; the line says "You stopped after" only where an item of the turn says "Stopped by
user" (refurnish's `userStoppedRuns`), whose own row shows only when the turn is opened, while "Run interrupted"
for any other reason stands after the last words; what the server says of itself (`Kind::Notice`, as after a
restart of it, which leaves the run cancelled without a stop) is of no turn: it keeps its row and adds no
time; a turn that a
subagent's report woke has a line of its own; a replaced attempt has no line of its own; a turn that
is only an answer has no line; more than three subagents are cut to three with the rest behind a press.

`turn_ends.mjs` compares these ends with refurnish's. Which replies stay is decided over every item of the turn, also
the calls that delegate to a subagent, whose own card is all that shows of them.

The words of one step depend on where it stands (`work::row_line`, `work::live_line`, against `step_words.mjs`):
alone a file change is "Changed 1 file" and a search of the web "Web search"; in an opened group they are the path
and what was searched for. The latest step of a running turn is its line also when it went wrong, with the red
sign, and a command there is told by its program (`work/program.rs`): "Running cargo", also when it just went well,
"Ran cargo" for an exit code that is not 0, "Failed cargo" for a call that failed. The program is that of the first
command that the shell does not do itself (`cd`, `export`, `read`); loops, conditions, subshells and flags of `sudo`,
`env`, `time` or `timeout` give only "command", where the web app reads some of them. What a row does not say, as
the words of a search of the web that stands alone, it shows when it is opened. A picture that was looked at counts as a file that was
read. Different: a tool this app does not know has the agent's name for it and what it was called with, where the
web app has a title. Notifications and the list's words for what an agent does have `work::line` as before.

`timeline::meta_last` then puts the buttons and the time of an answer (`Row::Meta`) under what followed
its words in the turn: "Stopped by user", an error, steps, the threads it made. A step that failed or
runs after the last words of a turn has its own row instead of being inside a group. The web app's
"Reply to this response" does not exist here.

A line of several steps holds the steps of one attempt, as the web app's does (`Stamp::made_in`,
`ThreadFold::attempt_of`, `timeline::push_steps`). The attempt is found by the nodes above an item. The
snapshot has those of its own items; a page of older rows, also the steps of a finished turn that are read
later, comes without. Most providers hang a thought on the turn's own node and each call on one of its own:
of the calls of such a page no attempt is known, so a thought ends the line of the calls before it, and a
call alone between two thoughts has its own words. Codex gives its thoughts nodes too: there they stay in
the line of the calls. Upstream does the same, so a long turn looks different from a short one in both.

Who stopped a turn its items say (`turn_fold::stopped_by_user`); without a word it was not the user, and
the line says "Worked for". One whose server went away has that too, and in sight below it the server's notice
or the row "Run interrupted Server restarted" (refurnish), with "One line per finished turn" and without; with
"Fold each turn's work" the reason stands under the line in place of "Stopped by you.", which upstream says
of every one.

`turn_fold::elsewhere` finds the items that are not of the turn whose run they name. The server puts the
line of a context handoff right before the message whose turn makes it, with that turn's run: it is of no
turn, has a row of its own in every way of folding and adds no time. A step that a later turn took over
(a subagent that was resumed) keeps its place and folds with the turn it stands in.

Side chats and the panes of subagents and linked threads fold as the setting says (`Folds::beside`), with
"Fold each turn's work" as one line per finished turn, for their "Working" line has no work under it.

## A step's row in the web app's words

- The live line of several steps has the latest thought over it (`Row::Live::thought`).
- An opened thought is titled "Thinking" or "Thought" and is drawn as formatted text; its whole text is
  fetched when the snapshot left it out.
  A thread is asked for in two of the web app's short forms (`opened::subscription`): every row once (`acceptCompactTurnItems`), and
  of a long thought, and of what a subagent that is over was told and answered, only the beginning (`acceptCompactItemBodies`).
  The bench's thread of 600 items is 72 KB so, 137 KB without, and 75 KB in the web app's form: its other forms save nothing
  once the socket is packed. A linked thread is asked for in the same way, a side chat only in the second, since it is not
  bounded. So the copy on this computer has the beginning of a long thought too, and without a connection no more of it can be
  read, as in the web app. A thought that was written out here stays whole at its end (`Entry::keep_thought`).
  Pages of earlier rows come in the second form too (`http::history`, `linked::history`): 99 KB of such a page are 69 KB. The web
  app asks for its own pages so, and has no such form for a linked thread's: there the field `acceptCompactItemBodies` is talia's.
  A server that does not know it sends the page whole. A side chat and a subagent have no pages.
  The form also cuts what a subagent that is over was told and answered, and leaves out a checkpoint's list of files.
- When the rest of an opened thought, or an output, does not come, a line says why, with "Retry" (`late.rs`). "Retry" opens the
  open row once more, for which the client asks again; the reason stays until the answer is there, and then the keyboard goes from
  the button to the row's own line. After a failed attempt to
  connect it says that the rest loads, or is tried again, when the connection is back, without a button: what failed is asked for again with the
  next connection (`Details::forget_requests`, `Main::steps_reconnected`), and of a linked thread also when its machine answers again.
  After a sleep the client tells of the connection before it gives up what was asked too long ago (`Worker::begin`): in a side chat
  and a linked thread such a refusal is asked once more (`Main::lost_before_this_connection`).
- Images, earlier messages and the diff of an approval have the same line and the same "Retry". Why something did not come, and whether
  asking again can help, is `Unloaded` (`client/src/unloaded.rs`): what the server says is not there, not allowed or too large has no
  "Retry", and the next connection does not ask for it either; so it is with a thought, an output and a linked thread (`linked::unloaded`),
  whose server may also be too old for the request. An image has the line in its own place, whose size does not change where it
  is known; in a place too small for words there is a sign, and the words are its name and its help (`late::in_box`); too narrow or too
  low for the button too, it has only the sign. "Retry" is also in the right-press menu of an image of an answer or a step. In a table or between
  words a box of a known size gets higher for the words of a failure, never for what only waits for the connection (`lined::say`). One that was lost
  with the connection says nothing but that it loads when the connection is back. An image from the web does not wait for the connection
  to the server: it is got without it. What is said of a file never has its whole address, which can hold a key to it.
- When an image's "Retry" goes, the keyboard is on the image, or on the box that says why it is not there: each place of an
  image has one key whatever stands in it (`media::place_of`), since a key that comes and goes moves the button in the tree, and in a line what
  holds it has one too (`lined::drawn`). The box keeps the keyboard while the next connection asks again. In the large
  view it is on the picture, on "Try again" or on "Close", and of a diff on the button of its own card.
- An image that got no answer is asked for once more by itself: the line may have died before the connection there is now
  (`Main::picture_missed`). One that the server answered with an error of its own (500) is not (`Refusal::is_servers_error`): it
  says why at once, as in the web app, and "Retry" or the next connection asks again.
- A new connection asks for images as a thread that opens does (`Main::pictures_reconnected`): in sight first, no more at a time than the
  line has room for, and those far away when they come into sight. What stands beside the thread or in an opened step is asked for at once,
  also a side chat's: it has a pane of its own, with its own pictures (`Main::tend_pictures`).
- Outside of a thread's words the same line and "Retry" stand for the screenshot of an annotation, the rest of a large file, a file that a
  viewer, the PDF page or the picture tab did not get, and of pull requests and issues a diff asked for by itself, more files, images and comments.
  What failed is a `late::Lost`: it keeps the number of the connection it was asked over, since the client gives up old requests only
  after it told of the new one. The next connection asks once more for what another try can help, in panes without a conversation too.
  The button that loads more, its "Loading" and its "Retry" are one button with one key; when it goes, the keyboard is on what holds it
  (`late::to_place`, `late::holds`). That shows the ring only if the button was pressed with a key, which is kept from the press on
  (`late::leaving`, `Main::late_by_keys`): the answer may come much later. Images and their large view do the same.
- What a forge or a tracker said is not shown in these places: it can hold a command line, a token or a path in more shapes than a filter
  knows. `Unloaded::of_host` tells one of a fixed set of causes from the tag, the reason, the HTTP status or a known phrase, and says it in
  this app's words; where none fits, that the host gave no reason that can be shown here. Most errors arrive as their sentence only, so the
  phrases are those of talia's and of upstream's server (`unloaded/cause.rs`). A command to sign in with is told from a list of this app's. The
  test `unloaded/sentences.rs` reads the server's source files that answer these calls: a new sentence there needs a cause, or a line in
  `WITHOUT`. A "not found" of a pull request keeps its
  "Retry", since another account can see it; that of an issue has none.
- A file that was on its way as the connection broke is refused after the next one is there, and is asked for once more then, if
  its tab is still there (`Main::get_bytes`, `pdf_unread`, `without_file_picture`).
- An image of a pull request that the server and the web both refuse says that its host gives it only to who is signed in there, or that
  it is gone: the two look the same. Images of the web wait for no connection to the server.
- A viewer shows "Loading..." while it is tried again, not the reason, as its page has room for one of them. The diff panel, the Code tab's own
  page, the lists of issues and pull requests, usage, environments and workflows said why before, in their own words, and are as they were.
- A linked thread says "earlier turns", as its button does. The
  button of a diff is named by its file, as an approval can have several.
- The task list's row names the step under way, or the next one: "Tasks 1/3 · Fill the oil".
- A command is shown without its shell (`inline_scripts::wrapped`: `bash -lc '…'` and the like). The
  wrappers of `cmd` and PowerShell are left as they are.
- Claude's `Skill` tool reads "Skill: name", and its details hold only the arguments.
- An opened read file (`file_read::excerpt`) shows its path relative to the workspace, the range of
  lines, the code in colours and, for a part of a file, the line numbers.
- The marks at the left edge are as wide as the free edge allows and stay hidden until the pointer is
  there when it is narrower than 48.
- A subagent's thread has "Subagent of …" over its rows, which opens the parent ("… on …" for one on another
  machine). The web app names the parent in the thread's header too; here the title is a tab, so there is none.

## Fold each turn's work

The Labs switch (`turnWorkFoldEnabled`, this device's, off by default) makes one fold of a whole turn,
however often it was steered or woken: "Worked for", "Stopped at", "Failed after" or "Limited at",
open from the start when it failed. A turn that a subagent's report woke folds with the turn that
launched it, and counts only the time each run worked. An attempt a later one replaced is under
"Superseded attempt". A running turn's work stands under the "Working" line, showing its end until the
line is pressed, with the tool calls shown open, "Thinking" at its end while nothing moves, and on the
line "Reconnecting" or how many tests failed (`client/src/timeline/turn_fold.rs`, compared with the
web app's `deriveMessagesTimelineRows` and `applyWorkingWindow` in `tests/upstream/turn_fold.mjs`;
when "Thinking" shows is drawn code there, so no comparison covers it). With the switch off no row
changes, and the web app too says "Worked for" then, not "Limited at". While a thread stands at a
usage limit the limit's rows are left out, so the run is marked (`RunTimes::limited`) and its line
says "Limited at" with no words under it; the strip says them.

Missing, against the web app: with the switch off a replaced attempt has no fold; an attempt is known
by its own node or provider turn, not by nodes under it; the running turn's closed window is a count of
rows by estimated height, not a box that scrolls.

At its end the "Working" line of a folded turn says one thing, the first of these: an approval that
waits (a press goes to its card and answers nothing), a question that waits (a press opens it and gives
the message field the keyboard), "Reconnecting", failed tests, a failed setup of the worktree, else the
lines changed. The warnings stand before it. As in the web app, a request inside a subagent's own
thread is not said there.

## Skipped runs kept

Labs, under "Workflows" while that is on: how many skipped runs a workflow keeps
(`workflowSkippedRunsKept`, the server's, 500 by default, at most 10,000). The web app's "Mixed"
is for several environments chosen at once, which this app's settings do not do.

A settings row lets its control go under the words when they would get less than 160 points (the web app stacks a row under 26rem); before, the words were squeezed to a sliver and drawn over.

## A message before the server answers (293)

`app/on_its_way.rs`: a sent message stands in its thread at once (the web app's
`optimisticUserMessages`). It is drawn only, held in memory and by nothing else; what a refusal or
a quit keeps is the field's and `unsent.rs`'s, as before.

- The id is made where the message is sent (`Outgoing::id`; empty: the client makes one), so the
  server's item (`Item::message`) and its queue entry (`Queued::message`) tell that they took it
  over. It also goes once the thread was read to the sequence of the answer, on `NotSent`, on a
  refused launch and with a forgotten thread.
- A run that is about to start (it waits for the checkpoint of the turn before) has its message in
  neither the queue nor, maybe, the items: `rewind::Facts::starting_messages` names it, and the row
  stays for that long, read or not.
- A path that sends a person's message calls `show_sent` before `Action::Send`: the field, a
  waiting send, the side field, `/side <words>`, a new thread's launch. A new one must too, or it
  shows nothing until the server does. "Try again" of an old message and what an app of an MCP
  server sends have no such row.
- A queued one stands in the queue panel, not in the conversation, with nothing to press. A steer
  has its three dots (below).
- Its pictures are decoded under ids of their own (`sending:`) and handed to the server's ids, so
  none blinks. A file's card says "Sending…" and cannot be saved.
- `Main::hear` gives the row its time: a key's handler knows none.
- A message with pictures uploads them first and could be overtaken by the next. While it is
  unanswered and has no row of the server's (`would_overtake`), the next waits as one waits for its files (`held-send`); a refusal changes the
  field, so the one that waits does not go. A side chat's field has no such wait: Return does
  nothing and the words stay.

## The stack a screen needs

Drawing a screen and doing what a press says is deep. "Connect" on the pairing screen needs between
2.25 and 2.5 MB without optimisations. In a release build every control of every scene was pressed
with 2 MB and none overflowed; with 1 MB "Connect" and the scene `html-page` do.

The app draws and answers on its main thread, which has 8 MB on macOS (from Apple's documentation, not
measured) and on Linux (`ulimit -s`, the usual setting). A test runs on a thread of its own, which Rust gives 2 MB: so
`native/.cargo/config.toml` gives the threads of tests 8 MB (`RUST_MIN_STACK`), and the walk its own
the same. That also gives 8 MB to the threads the app starts for itself, such as a connection's,
while they have 2 MB in the released app: a test does not show an overflow there, and the measurement
above says nothing about them, as a scene starts none that talk to a server.

## "Finish review" in a pull request's head

The head's button opens the review at the button, over the page, with the keyboard on its field.
Escape, a press beside it and its "×" close it; a review that was sent closes it too. While it is
open the field of the Summary tab is not drawn, so there is one field and one draft. What is sent is
unchanged. T3 Code's redesigned web app opens its composer's popover from a floating comment button
in the detail's bottom corner (`WorkItemComposerPopover.tsx`), which "Finish review" opens too; the
app has no such button, so the popover opens at the button that was pressed.

Missing: the guide's "Finish review" (the last card of the review guide) still only goes to the
Summary tab; T3 Code opens the same popover there.

Known from the review and not repaired (read in the code, not tried): in a split view the popover
lies in no pane, so with another pull request's composer beside it the keyboard may not be on the
popover's field until that is clicked, and its microphone does not give the keyboard back to it.
"Close with comment" and "Reopen with comment" leave the popover open. With two servers on the
window, going to the other one while it is open can leave it to open again on the way back.

## A failed run is said once

The row of the failed run says it, with its time and "Retry"; "Run failed" over
the field (`failed.rs`) is drawn only while no row of the pane says the words of
the thread list (`Main::error_row`). Which row that is follows the redesigned
web app (`retry::source`, recorded by `tests/upstream/thread_error.mjs`): an
error item of the latest run, or of the run that ended last, with the same raw
words. Our items have no node, so its filter for the root node is not there.

- "Retry" stands at the latest run's error row whatever the list says, and at
  the line of a folded turn ("Fold each turn's work"), which says the words
  itself. A thread that takes no messages (a provider's subagent) has none: the
  server would refuse it. A workspace that failed keeps its own button.
- Nothing is drawn over the field until the pane's rows are loaded and are not
  behind the list (`notices::behind`), or the strip would flash.
- "Retry" comes up by itself, so the pointer is heard only after a double
  click's time, and then through `keys::meant_for` (`failed::presses`); the
  keyboard at once, but not under a list, a dialog or the details card.
- "Scroll to end" names the error: the row may be out of sight and nothing else
  says it.

## An open thread that the list leaves out

A machine can come back with older data, whose list lacks a thread that is open. As in the web app
(`resolveThreadRouteRenderState`) the thread's own stream decides: `app/threads/unlisted.rs` keeps its last row while nothing
says that it was archived or deleted (`ThreadView::put_away`), so the tab, the conversation and what is typed stay, with
"Could not sync messages" over the field. Only a new whole list does this; a thread that leaves by an event closes its tab at
once. The sidebar does not list it.

- Different: once another tab is in front the conversation is let go. Coming back shows "This thread is no longer available."
  over the field, which has its words, until the machine has the thread again. The web app has a copy.
- A tab that was not in front stays only while something is written or attached there. One that was only read from the copy
  after a start closes, and so does one of a machine that has to be paired again.
- A thread that was deleted while this app was away is refused like one the machine never had where its deletion is not
  replayed: after a long time, and in a tab that was not in front. Its tab then stays until it is closed by hand. By its
  code the web app does the same while it holds the data.

## A thread whose folder is gone

Exists (`app/missing_folder.rs`, `missing_folder_view.rs`, `client/src/missing_folder.rs`): when the latest run failed with
the server's "This thread's workspace folder no longer exists…" and the thread still names that folder, the server is asked
once (`filesystem.getMetadata`), and once more on a new connection. While the folder is gone, "Workspace folder missing" with
its whole path and "Check again" stands in a box at the end of the conversation, as in refurnish, and the failed run's strip
over the field is gone. The words stay in the field: nothing is
sent, retried, gone on with, compacted or sent now from the queue. A server that may not be asked holds nothing back.

- The other ways out, where the thread can be moved (`Main::may_change_folder`): "Change project folder", or "Choose folder" for a
  thread in a worktree or without a project, opens the folder browser of "Add project" as a step of its own
  (`Step::Workspace`); "Continue without project" asks in the dialog of "Move to project" (`Move.scratch`). Both send
  `threads.moveWorkspace`. The strip goes by itself: the run then speaks of a folder that is not the thread's.
- Missing: a thread shown beside another (side chat, subagent) has no banner and can still be sent to. "Resume" and "Clear" of
  the goal line and an embedded app's message are sent too.
- Different: `/fork` and `/clear` wait for the folder like any message, and with a question open the round Send button is off
  (Return and the question's own buttons answer). A thread opened only after a new connection keeps the last answer until
  "Check again".
- Different: once the folder is there again the failed run's strip with "Retry" comes back. The web app hides that error.

## What went wrong has a way on

- A provider's raw error (JSON of an API or a gateway) stands whole on the error's own row, as plain text with its lines
  (refurnish), beside Retry. The Labs line of a folded turn has its sentence, what one can do, "Show details" and "Copy error"
  (`client/src/readable_error.rs`, against `tests/upstream/readable_error.mjs`; `readable_error_view.rs`).
- The warning that an MCP server needs a sign-in has "Sign in", and for a session that may change the settings "Turn off"
  (a server of the agent's own) or "Don't ask again" (one talia gives it, if the server knows that setting).
  It stays in sight when its turn folds, in every way of folding; other notices fold with the work only in Labs.
- A search of the web opens to what it found; a page that could not be fetched is stored as one result whose snippet is the
  reason. A failed search of files opens to its reason too.
- The line of a subagent that has ended is drawn as a subagent's own (`thread::agent::Report`): first words, model and
  effort, how it ended and when. Without a record of it the plain line stays.
- A subagent the list does not have opens beside the thread (`Main::open_subagent`). Only the innermost cause of the server's
  refusal tells a thread that is gone from one that could not be read (`rpc.rs::of_no_thread`); a thread that is gone has no
  field.

## Lines of work in the conversation

Refurnish's `WorkLog.tsx`: every line of the agent's work (a tool call, a group, a divider, a wake, a
compaction, a fork marker, a notice) is `rows::work_line` (24 high, a 16 pt sign in a column of 24,
`look::WORK`) with the space of `rows::apart` under it; none has a rule. A new kind of line uses
both. The "Working" line keeps a rule only for a thread without a message field (one that runs under
another), as refurnish does.

Not there yet: an answered approval (`approval.rs`), the linked view's agent, question, approval and
fork lines (`plain` and `signed`) keep
the old shape (a 14 pt sign, gap 10, 13 pt words, no column for the sign). "Created thread" and wake lines have no `rows::apart` space. What a wake line opens is
indented 24, its words start at 30. In a narrow pane a compaction line that worked is cut off, so the token
counts can go (refurnish wraps it), and its duration is not in its label.

A message not read yet, or still on its way, has three dots beside its bubble and no words
(`events_view::pending` and `beside`); the words are in the help and the label. They are the one loop
in the conversation (`rune::Cycle`, still at 0.7 with reduced motion).

`turn_fold_view.rs` (the Labs switch) still has its own larger head with a rule under it.

## The logo

`app/src/logo.rs` draws the files of `docs/design/logo` themselves (`include_str!`), so a changed file changes the app.

- **Where:** the drawn name with タリア under it (`name-ja.svg`), one picture called "talia", at the top of the list, on the
  first pairing screen, the welcome and About. The cards' list has room for it at every width. The short list has it from
  296; a narrower one has the mark, the t, and one under 230 neither.
- **The mark's cut is open** while a thread of the list works or starts, on any server in the list; so only a narrow
  short list shows that. It is one drawing in place of the other: nothing moves, so there is nothing to redraw and nothing for reduced
  motion to stop. The opening and the blink of `mark-opens.gif` are not built.
- **Colours** are the files' own, by whether the look is dark, also under a theme of the user's.
- **Linux:** the app gives its windows the icon that `native/scripts/mac-icon` drew. The package has the desktop entry
  and `assets/icon.svg` beside it. Tried without a window only.
- Rune draws an icon in the middle of a square, whatever its shape: `part` cuts out what a file has drawn.

### The old icon in a Mac's Dock (`client/src/dock_icon.rs`, `dock_icon/entry.js`, `app/src/app/dock_icon.rs`)

- **An app that is kept in the Dock keeps the picture it was kept with**, whatever an update brings. Tried on macOS 15, 26 and 27: a new
  build number, a new name of the icon's file, a new time, `lsregister`, `setIcon`, a new start of the Dock all leave it.
  `applicationIconImage` changes it only while the app runs. The picture hangs on the Dock's own mark of the app (`tile-data.book`):
  an entry with only the app's place and name gets the new one and keeps it, one that is taken out and put back as it was does not.
- So the app says it once, over the window, with a button. **Only the press** writes the entry anew in its place and starts the Dock anew.
  The script runs in `osascript` by itself, asks for no permission, goes on when talia quits, compares every other entry with what it
  was, and puts the earlier list back when anything is not as it should be. A Dock that a profile manages is left alone, without a word.
- **Who sees it:** talia was on this computer before the letter t was given out (the time its folder was made, `Store::since`), and the
  Dock's entry was made for an app from before it (the mark says when that app was made, and no update changes the mark). Not "was
  just updated": somebody may have gone to the new icon long before the version with the message. A person who has put talia into
  the Dock anew has a newer mark. `dockIconSettled` on this device ends it for good, once it is repaired or put away.

## The card's workspace row

A thread in a worktree is named by the worktree's folder, not by the word "Worktree". A right press
on the row (also on "Local checkout") offers "Copy full path" alone, and the folder's path is its
tooltip (`BranchToolbar.tsx`). The card's own menu opens from every other place on the card, as
before, but not from this row.

Missing: T3 Code's row has another icon for a worktree.

## How wide a pull request is beside its list

43% of the window, as T3 Code's right panel starts (`PullRequestsPage.tsx` at `6deba9acf3`; the
server's pin has half), but the list keeps 360. It was 45% of the pane: at 1360 wide the Code tab
was under the width from which a file row says its folder, so two files of one name looked alike.
It is 584 there now. The Issues page lays out the same way and has the same width. In a pane under 720 what is chosen still stands in the list's place.

Missing: T3 Code's panel can be dragged to another width, and keeps it.

## The keys that send a comment

As in the web app at `6deba9acf3`: the chord stands inside the button of an issue's "Comment" and
of a pull request's "Comment" / "Submit review" (`PullRequestSubmitKeyHint`), and as "Ctrl + Enter
to send" under a new line comment of a pull request, in the changes and in the guide
(`DiffCommentAnnotation`), as the Diff tab already had it. Missing: the microphone of an issue's
comment; a reply to a conversation has no hint in either app.

## How long a notice stays

T3 Code sets the time per notice, not per kind (`timeout: 0` stays until it is closed). A failed
commit, push or pull request was gone after five seconds, and with it the reason.

A failed pull or "Git initialization failed" is of the thread it was asked from, as there: it is not
drawn over another thread or a page.

| Notice | T3 Code | Before | Now |
| --- | --- | --- | --- |
| Commit, push or pull request failed | stays | 5 s | stays |
| "Pull failed" | stays | 5 s | stays |
| "Git initialization failed" | 5 s | 5 s | 5 s |
| What git did, asked for by a key | 10 s | 5 s, 10 s with a next step | 10 s |
| History that was not imported | stays | 5 s | stays |
| A clone under way | stays | stays | stays |
| A clone that is done | 8 s | 8 s | 8 s |
| A clone cancelled or failed | stays | stays | stays |
| "Started in background" | 5 s | 5 s | 5 s |
| "A background prompt could not be sent" | stays | stays | stays |
| "Could not start {model}" with "Allow retry" | stays | stays | stays |
| "This model accepts audio" | 8 s | 8 s | 8 s |
| A linked prompt: hidden characters, or a draft to replace | stays | stays | stays |
| Threads being restored | stays | stays | stays |
| Loading a thread's context | stays | stays | stays |
| "Message not sent" after the field was emptied | stays, it holds the only copy | the app has no such notice: the words go back into the field, before what was typed since | |
| A device asks to connect, devices connected through T3 Connect | stays | the app had no such notice | stays |
| "Permissions have changed" | stays | the app has no such notice | |
| The request for a GitHub star | stays | the app has no such notice | |
| A host asks to connect | stays | the app has no such notice | |
| Triage starting, or not started | stays | the app has no such notice | |

The history that was not imported is an error here whose title is the words; T3 Code titles it "Some
history was not imported", as a warning, with the words below. Only its time is changed.

## What the rows of the work say

As in refurnish: a command of several lines stands on one, its lines one after the other
(`titles::heading`); a thought's title is without its `**` (`work::plain`); a call that read a
thread says "Read thread “its title”", with the title this server's list has now or else the
answer's (`Call::thread_read`, `Aside::reads`). An answered question is one line, the question in
the quiet ink and the answer in the ink of the words (`ask::told`); the lines that tell the agent
where a file of the answer is kept are left out (`requests::files`), and the open row shows the
files. In a linked machine's thread only their names are said.

Any `/compact` is the compaction itself, typed or not (`ThreadFold::compaction_runs`). A typed one
stays a message of the thread (its Retry, the turn it begins, the words of the up arrow), and only its
row is the line of the compaction (`timeline::compaction_rows`), from the start and without "Working".
One that failed says why on the same line.

The bar of a subagent that its provider's program runs says the effort and how it does, "Completed in
12s", from the latest `root_turn` node without a run (`agent::Alone`).

What did not work is one line over the field with "Show details" for all of it (`failed::details`);
the words are measured by their number, not by their width.

## The map of machines in the settings

`machines_map_view.rs` draws what `talia_native_client::machines_map` lays out, in the layout's own
coordinates; one `scale` fits the whole to the page. Settings, "Environments" shows it from 480
points on, else the list. The choice of the list is not kept over a start.

- **Asking for links is not free:** a server tries each linked machine when it is asked. So the map
  asks each when it comes up and when that one can be asked again (`map-asks:<id>`, which is there
  only then), never by the clock.
- **Links have no elements of their own for the pointer.** The ground of the map hears where the
  pointer is and looks for a line within 7 points (`Lines::at`). What is on a line can also be
  reached by the keyboard: the name on it, or its row in the details of its machines.
- **The layout is kept** until the graph, the open stacks or the width change: each move of the
  pointer draws the map again.
- **Removing a machine** chooses it on the map, because its question is in its details. Choosing
  something else takes the question away.
- One way per machine is shown: the app keeps one address for each.
- **A view set by hand** (`moves::Held`) belongs to the shape of the map (`moves::shape`): another
  machine or link, and the whole map is shown again. Opening a stack keeps its card in place, and
  closing it goes back, as `anchorFleetView` does. Views change at once, without a movement
  (`instant_changes`): the place and the size of the drawing would not arrive together.
- The wheel alone scrolls the page. With Control or Command, and with a pinch, it zooms.
- **Links from the map** (`app/map_links.rs`): a plus drawn to a machine, "Link", "Link back…" and
  "Forget" only open the dialog and the question of the page "Linked machines", on the server that
  links (`linking::State::on_map`), which name both machines. The address is in the dialog to be
  read, and the request names the machine that must answer (`expectedEnvironmentId`) as long as its
  address is not replaced by another.
- **One machine, by picking it** (`app/link_one.rs`): the dialog lists the saved machines, those that
  only the account has, and "Another address…". Where this app is connected to the picked one and
  may make codes there, it makes the code after "Link", for the machine as it was drawn; a machine
  with another name or address since gets none. The steps are errands of `app/link_several.rs`, so a
  code whose link fails, or whose dialog is gone, is ended. Else the dialog says why, and takes a
  code that is typed. A code that is typed is used, whatever the app could do by then. A machine
  that is switched off is not switched on from here: that shows the machine, and the dialog would
  go. A link that is there is replaced by another one, so every dialog asks for the list of links
  and makes nothing before it is there (`Main::links_since`), the dialog says which link and access it replaces, and one that came or changed since the
  press is left alone (`Held`). Not built: a code through a third machine (`peerLinks.pairLink`), and "Also link back" (a
  link to several has it).
- **Several machines at once** (`app/link_several.rs`): here the app makes the codes itself, after one
  dialog that lists every machine, the direction and the access. "Link" takes the plan that was
  drawn with it; each link is held against that plan before its code is asked for and again before
  the code is used, and a machine with another name or address since gets none. A code is in the
  answer of the server that made it until the window's next look and then in one
  `peerLinks.link`; only its id is kept, to end it when the link fails or the dialog goes. A code
  whose request got no answer has no id here and ends by its own time, five minutes. After a run
  the lists of links are asked for again, and until then nothing can be picked: a link made without
  an answer is not made twice. Unlike the web app a machine that cannot make codes for links, or
  whose session is not known yet, is said so before the press.
- With one machine picked and a plus dropped on it, or on a group, `Graph::link_action` says which
  dialog it is, as `fleetLinkAction` does. Machines known only from links need a code each and are
  offered one by one.

## The report box

`app/report_box.rs`, `report_box_view.rs`, `client/report_box.rs`. The rules for what may be public are in `talia-reports.md`.

- **Where the button is:** a conversation's message field ends at least 32 points before its pane, and the button (24 points, 8 from
  both edges) is in that gutter. Everything else that can lie in the corner reaches the edge, so it ends `BELOW` points
  higher: a page, a terminal, a browser, the details card. The settings have no such room: the button is not shown there,
  and the command palette opens the box. Over a page the button is in the page's pane, before the page: so a press on
  it while a list of the page is open closes the list, as anywhere beside it.
- **What is filed is what was read.** Once the text is there, no later answer of the agent changes it. "File issue" works
  only while the server's last look was at exactly this text (`looked_at`); it looks when the typing rests for 0.6 s.
- **The agent is a thread** (`report-box:<id>`) that this app started as it starts any other: in the project of a talia
  checkout if the server has one, else in the folder for threads without a project. The sidebar does not list it; the box has
  "Open thread", and tells nothing over the window (`Facts::listed`). It is a Claude; every
  other program writes without a thread (below). Other clients of the server list it as "Report to talia". It is archived when the report is done with.
- **What was written** is kept as the words of a message field are, under the key `report-box`; the text that the agent
  wrote and the person changed is kept by the thread's id. A start that fails puts words and pictures back.
- The button shows the reports of one server: where a report waits or is on its way, else the one with the keyboard. Words on a
  server that is too old for reports do not count.
- **Which account writes** (`report_box::model`): the configured one if it is a Claude with room, else the first of the server's
  list that has room. "Room" is the rule by which the server holds delegated work back (`exhausted_window` of
  `talia-launch-slots`); load balancing ("Auto balance") chooses machines, not accounts, and has no part in it. "Try again" sends
  the whole failed message once more (`retry::payload`), with another account if its own is at the limit. Where none has room
  the box says when the first one resets.
- **Settings, Reports** (`fault_reports_view.rs`, kept on this device) says what the button is for. `reportButton` hides the button; the box
  is then opened there or from the command palette, and what waits is still in it. `reportWriter` has the choice by server:
  nothing is "Any with usage left" (a healthy Claude with room, then another program with room: `report_box::writer`), and a
  chosen one is never replaced by itself. At its limit the box says so and offers another one for this report, by a press.
- **Everything but Claude writes from the words alone** (`report_box::way`, `write_alone`): one request to the server, no thread,
  no pictures, files or source, and no question back. The text comes back as one that the person changed
  (`report-text:report-box:alone-<id>`), so it is there after a restart. Closed before the answer, the app has the words in the
  box again and says that they may have been sent, as for a thread. Which providers may, and why the others may not, is in
  `talia-report-sender.md`.
- **A server that takes no reports from this sign-in** (`ReportsForbiddenError`: a session that is not the desktop app's, as
  `talia auth session issue` makes one) is answered with what to do (`fault_reports::refused`), here and in Settings,
  Reports, and everything typed stays. The app renews no sign-in for it: pairing itself always gives a good one.

## Composer context

`persistComposerContextStrip`, kept on this device. When on, a started thread has a strip under the
line of the message field: the machine where there are several, the checkout, and the branch with its
list (`choose::context`). The line then has no branch button. `menu_under` says which button opened
the branches' list, as the details card has a branch's row too. The checkout is words, but for a thread without a message yet: there it is a button,
here and on the card, between "Current checkout" and "New worktree" (`app/started_workspace.rs`).
The first message then makes the worktree from the thread's branch, which the branch list then only
chooses, without a checkout. A launch takes no access or mode of a thread that is there, so those are
set first. Not as the web app: a message held for its files is not sent once the thread is left, and
a project of several repositories leaves them to the server.

## Scheduled tasks with none yet

The page says what a task is, offers upstream's three examples (`schedule_form::TEMPLATES`, held
against `scheduledTaskTemplates.ts` by `task_templates.mjs`), where a task may be made, and says how
a run works. A press opens the dialog of a new task, filled in.

## Where a scheduled task's runs go

"Destination" and "Delivery", with the web app's words and wire. The model of `schedule_form::Form`
follows `ScheduledTasksSettings`: a change of project, machine or destination lets the bound thread
go, and `threadId`, `sendMode` are sent only where they changed. The list of threads is the kit's
`Combobox`, newest first and searched by title. While a thread is bound the form shows its model in
place of the picker. The question before deleting such a thread names the task that goes with it,
which the web app's does not; it uses the list of tasks the app last heard and asks nothing new, and it does not name tasks of side
chats or subagents that are deleted with the thread.

## Scheduled tasks of one project

The page has the picker of a project, as the web app's: it lists the tasks of that project's copies on
every machine that has one, and a new task starts in it. It has no picker of a folder: the tasks of all
folders of a project are listed together, unlike the web app, where one folder can be chosen.

## A keybinding's "when" menus

The field's text is the condition. The menus read it, change one part and write it anew
(`shortcuts/when.rs`); nothing else is kept, so what is typed by hand stays until a menu is used.
They stand under the field, where the web app has a popover.

A server takes at most 256 characters. The web app's words for a condition have more spaces and brackets than what was typed: 51 times
`a` with `&&` between them has 151 typed and 349 in words. Where the words are too long, the field, the menus and what is sent have the
short form (`page::kept`); the table and the conflicts go on with the words. Without that such a line could be neither changed nor
removed: the server refused its condition.

## Scheduled tasks of one checkout

The list is for all checkouts of the chosen project until one is picked after "in". The pick is kept
beside the chosen project (`Remembered::checkout`) and holds only while it is that project, so a
checkout picked on another page narrows the list too, as the web app's `checkout` parameter does.
The folders offered are those of the shown machine; picking another machine drops the pick.

## The server's "T3 Code" is shown as talia

On the wire the server's sentences say "T3 Code", or only "T3", for the unmodified web app. `client/src/own_words.txt`
lists each one that speaks of the running program, as it stands in the source, and `own_words.rs` changes
a text only if the whole of it is one of them; what the server filled in stays. It is applied where the
server's own words are read (items of a thread that the server words, refusals, the states of providers,
limits, devices, trackers, sign-ins and workflows, why there is no browser or a process was not signalled, a thread's last error), never to a message, a title or
a tool's output. So copying, finding in the thread, reading aloud and notices have the words that are
shown. `thread/limit.rs` compares an item's error with its session's and gets both as they came. The file of
a thread that an agent reads has the wire's words.

A text that holds more than one sentence is changed whole or not at all: longer forms stand first in the
table, and what is open at an end of a sentence may not name it. The Mac's "Files and Folders" lists the
app that started the server, which the words do not say, so that sentence names both.

A new sentence with "T3 Code" or "T3" in a crate fails the source rule `own_words` until it is in the table or
among those that stay, with a reason.
