# The native app's conversation, as built

What `native/` does with a thread. The layout of the workspace is in
[`../native.md`](../native.md).

## What exists

| Part | The web app (commit `6deba9ac`) | Here |
| --- | --- | --- |
| Output of an open row | `orchestration.subscribeCommandOutput` for commands, `getTurnItem` for tools and edits | `client/src/output.rs`, `client/details.rs`, `app/src/printed.rs` |
| Approvals | the card, its buttons, the keys, a message that declines | `client/src/requests.rs`, `app/src/approval.rs` |
| Questions | one at a time above the message field, digits pick, free text | `client/src/requests.rs`, `app/src/ask.rs` |
| "Paused at" | while a thread waits for an answer | `client/src/timeline.rs` |
| Sending | the access mode first, pictures stored with `assets.persistChatAttachments`, then `message.dispatch` with the model | `client/src/send.rs` |
| Steer, queue | Return steers, Ctrl or ⌘ with Return queues; a queued message is removed or sent now | `app/src/composer.rs`, `field.rs` |
| "vs main" | `review.getDiffPreview` when the status changes, else the status' counts | `client/src/vcs.rs` |
| Project actions | `terminal.open`, `write`, `attach`; a new one saved with `projects.mutate` | `client/src/client/run.rs`, `app/src/actions.rs` |
| Under an answer and a table | copy, and the time | `app/src/rows.rs`, `tables.rs` |
| A code block | its file or language, a wrap switch (on at first), copy | `client/src/code_blocks.rs`, `app/src/code_blocks_view.rs` |
| A table's button | a menu: Markdown, CSV, HTML, text for chat apps, written as the web writes them (`tests/upstream/tables.mjs`) | `client/src/code_blocks/table.rs` |
| A Mermaid block | the diagram, a button for its code, copy; its source while it arrives or if it cannot be drawn | `app/src/code_blocks_view.rs` (Rune draws it, no browser) |
| A link to a page | no underline, a globe or the GitHub mark after it | `app/src/look.rs` |
| Model, effort, access, branch | `server.getConfig`, `vcs.listRefs`, `vcs.switchRef` | `client/src/catalog.rs`, `app/src/choose.rs` |
| `https` servers | the system's certificates, hosted pairing links | `client/src/transport.rs`, `pairing.rs` |
| Several servers | a list at the foot of the sidebar: switch, "Add environment", remove | `client/src/store.rs` (all that keeps a token), `app/src/environments.rs`, `app/machines.rs` |

## What surprised

- The server leaves the output of commands and tools, and every diff of an
  edit, out of a thread. A row asks for it when it is opened and stops when it
  is closed.
- A message sent while an approval waits declines it: as the answer's feedback
  where the driver takes feedback, else a decline and then the message.
- The colours and carriage returns of output come from the server's own
  terminal screen, `crates/talia-thread-stream/src/command_output`, compiled
  into the client by path. A change there is a change of the app.

- The web app connects to every saved environment at once and lists their
  threads together. This app shows one server at a time; one that was opened
  stays connected, with what was written there, until the app is closed.
- Rune's own drawing of a diagram it cannot draw is the bare source, with no
  head, so the app gives it a renderer of its own. A renderer keeps Rune from
  caching a text, so only a text with a diagram has one.
- A queued message is not a turn item: the list comes from the runs that wait
  and their messages.
- Rune reads only text from the clipboard, so a pasted picture is read with
  `arboard`. On a Mac, Command-V may go to the Edit menu before the field sees
  it: nobody has tried.
- A covered window of Rune's burns a core once a late fallback font (emoji,
  CJK) has arrived: it keeps asking for a redraw that a covered window never
  makes. `native/vendor/rune-host` is Rune's crate with that one condition
  repaired, put in its place by `[patch]`; its README says when to delete it.
  That a covered window rests was seen on the Mac and on X. That an uncovered
  one draws at once, in the new fonts, was seen on X only: the Mac half is open.

## Keys and the menu bar

- With ⌘ or Ctrl a keyboard gives a letter as `Key::Command`, not as text. A
  shortcut asks `keys::letter` (`app/src/keys.rs`), and its test sends what a
  keyboard sends (`app/tests/it/keys.rs`).
- On a Mac, Rune and winit give the app menu, Edit and Window. `app/src/menu.rs`
  adds Settings, New Thread and View. Its entries let the window take their key
  first, so a key is handled once. Nobody has seen the menu bar on a Mac.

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
- Missing: the chip's pencil (a press on the chip opens the comment), a press on
  the card of another thread only opens that thread, and dictating a comment.

## The terminal

A tab of the panel: "+" → Terminal, or Ctrl/⌘ J. `alacritty_terminal`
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
- Not tried: a Mac, an input method, a screen reader over the grid.

## The preview browser

A tab of the panel: "+" → Browser, where the server has one. Rune has no web
view, so the app does what the web app does in an ordinary browser: the server's
headless Chrome draws the page and `/api/preview-stream/ws` sends pictures of it,
with the pointer and the keys going back. `client/src/browser.rs` and
`browser/stream.rs`, `app/src/app/browser.rs`, `app/src/browser_view.rs`, tests
with a real page in `app/tests/it/browser.rs`.

- A picture is read on the socket's task and put into the image (`rune::Pixels`),
  which draws that image again and nothing else: a page that rests draws nothing.
- Only the tab that is shown has a socket. A tab the agent opens gets a tab of
  the panel, and opens the panel if it is put away.
- The page takes its size from whoever moves it, so the size is said again when
  control comes to you.
- Missing: choosing files for the page, sound, input methods, the web app's
  floating small player, its zoom and device sizes, screenshots and picking an
  element for the agent.

## Devices

A tab of the panel: "+" → Device, as the web app's `components/device`: the
setup, the list, and one device's screen with its buttons, in a flat frame.
`client/src/devices.rs` and `devices/` (what the server says, the words, the
input messages, the screen's sockets), `app/src/app/devices.rs`,
`app/src/devices_view.rs`; `testing/src/devices.py` is a stand-in device hub.

- Pictures: an iOS simulator's `stream.mjpeg` through `/api/device-hub`. An
  Android emulator's only stream is H.264, which the app does not decode, so it
  takes screenshots while the tab is shown (up to four a second after a press,
  one a second at rest, none while the window is behind others). A Simlock pool
  is taken the same way. A picture
  equal to the last one draws nothing.
- Only the tab that is shown watches. A device that an agent opens gets a tab; a
  tab you closed stays closed.
- Tried only against made-up pictures: the iOS stream and turning it, Simlock
  and EAS hosts.
- Missing: the 3D phones and foldables, the floating player, device tools
  (appearance, text size and the rest), the accessibility overlay, renaming a
  tab, sound.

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

## Threads in the list

`app/src/app/threads.rs` and `threads/`, `client/src/threads/`,
`app/src/row_menu.rs`, `delete_dialog.rs`, `setup_card.rs`.

- A new thread is launched with its first message
  (`orchestration.launchThread`), in the project's folder or a new worktree,
  whose setup is shown above the answer.
- Right-click on a row, or the Menu key on one: pin, snooze or wake, settle,
  mark unread, rename, regenerate title, copy link, copy other (thread id,
  branch, path), archive, delete. On the pointer's arrival a row has buttons:
  "Snooze thread" and "Settle" on a card, "Un-settle thread" and "Wake thread
  now" on a shelf.
- Snoozed threads have a shelf; the window wakes them when their time comes,
  which the server does not tell. "Custom…" takes a length, or a day and a time
  typed as `YYYY-MM-DD` and `HH:MM` (the web app has a calendar).
- "Copy link" copies `{server}/threads/{environment}/{thread}`, the form the web
  app takes back as a link to the thread; the web app copies the same path under
  its hosted address.
- A thread whose subagent or side chat asks is not held by its snooze and
  cannot be snoozed, for as long as it asks (`threadRaisedHandWhileSnoozed`).
- Side chats, subagents and workflow steps are in no list
  (`Section::Unlisted`), except a workflow's step while it waits for an approval
  or an answer: for the others the parent's row says it. A deletion
  takes side chats and subagents along (`orchestration.getThreadFamily`, which
  does not name archived ones), and the question says so.
- A worktree is removed only after its own question, and only if
  `orchestration.getWorktreeThreadIds` names nobody who stays, asked again
  after the thread is gone, and without force. No button of a question answers
  until a double click would be over.
- On the desktop, Return on a focused button does not press it unless it has
  `press_on_return`; the dialog's buttons do.
- Not built: the toast for a new title that fails later (only a refused command
  is said), dismissing "Woke" from the clock button, the link to the settings of
  the listed times, the menu's entries for groups, moving a thread and guests.

## Git, editors and pull requests

`client/src/commits.rs` (what is offered, the run of `git.runStackedAction`, its
progress, recorded from the web's own code by `tests/upstream/commits.mjs`),
`app/src/app/commits.rs` and `app/src/git_actions.rs` (the card's buttons, menu,
commit dialog, default-branch question, list of editors), `…/pulls.rs` and
`git_actions/pull.rs` (the card's pull request row and its page in the panel:
reading and merging). The method that was chosen last is kept only while the
app runs.

- The web hides the card's git actions until they are switched on; the native
  app has no such switch and shows them.
- Not built: publishing a repository, cancelling a push, keeping the preferred
  editor across starts, commenting and reviewing on a pull request, its diff,
  auto-merge and stack merges.
- Of several open links the web names the top of a stack; here the newest wins.

## Places: the message field's menus, attachments and projects

`client/src/places/` (the rules, checked against upstream's answers from
`tests/upstream/places.mjs`), `app/src/app/places.rs`, `app/src/app/project.rs`,
`mentions.rs`, `attachments.rs`, `add_project.rs`, `project_menu.rs`,
`clone_banner.rs`.

- `@` files and folders, `/` commands, `$` skills; pictures with thumbnails and
  other files as attachments; a model of another provider in an existing thread.
- A project is added from a folder or by cloning a Git URL, renamed and removed.
  Removing deletes its threads and never its files; the question's button ignores
  a press for half a second, and the command names the threads that were counted,
  so the server refuses if there are others by then. A shell item the client
  cannot read holds that count's sequence back and has the list asked for anew.
- `projectClone.start` answers when the clone has only begun. The banner over the
  message field follows `subscribeProjectClones`; nothing is sent until the clone
  is done.
- Not built: HEIC and TIFF pictures, pictures over 10 MB, the web's clone toasts
  (a clone is only shown while its project is open), filtering the list by
  project.

## Pages, and usage

`app/src/app/pages.rs` and `pages_view.rs`: a page is opened from the foot of
the sidebar. `client/src/usage.rs` sums one environment's answer and words the
numbers (recorded from the web's own code by `tests/upstream/usage.mjs`);
`app/src/usage_view.rs` and `usage_chart.rs` draw the sheet and its chart.

- The web asks which agents may be read before it shows anything; the answer is
  saved on the server as each provider's `usageAccess`.
- The Limits tab (the one it opens on) pools every login of a provider:
  `client/src/usage/pools.rs`, recorded from the web's code by
  `tests/upstream/pools.mjs`; drawn by `app/src/usage_limits_view.rs`.
- The access question needs the session's scopes,
  which only `GET /api/auth/session` says (`Source::Own`).
- Not built: redeeming a reset credit (they are only counted), the filter of
  providers, a model's dialog, model prices, several environments, keeping the
  chosen period and metric across starts.

## Keys, notifications, "looked at"

- The thread keys (`client/src/keyboard.rs`) read the server's `keybindings`, so
  the user's own apply. ⌘K goes to the sidebar's search: there is no command
  palette. The web's number badges on held ⌘ are not built.
- When to tell of a thread (`client/src/alerts.rs`) is checked against the web
  coordinator's own code (`client/tests/upstream/alerts.mjs`). Off until chosen
  under Settings, General, as there. Not built: "Sound only", in-app toasts.
- macOS posts only from the `talia.app` bundle (`scripts/mac-app`), after the
  user allows it; `cargo run` can post nothing. Not tried on a Mac with a
  person at it.
- `client/src/activity.rs` sends what the web app's activity reporter sends, so
  the server fetches the open folder while the window is looked at.

## Tabs, and what split panes need

`client/src/tabs.rs` and `tabs/` are the web app's `layoutModel.ts`: columns of
panes of tabs, sizes, ghosts (a tab that is only looked at), launchers. Its
answers are recorded by `tests/upstream/tabs.mjs`. `tabs/kept.rs` keeps the
layout and the last 20 closed tabs in `tabs.json`, by server. `app/src/app/tabs.rs`
is the state, `tabs_view.rs` the strip, the new tab and the menu.

- One pane is drawn. The open thread and the tab with the keyboard always go
  together: whoever opens a thread ends in `Main::switch`, which gives it a tab
  (`show_tab_of`); whoever changes the tabs goes through `rearrange`, after which
  the thread follows. Do not set `selected` anywhere else. `put_away` is the one
  place where a thread is left, `leave_thread` leaves it for none.
- Settling, snoozing, archiving and deleting close the thread's tab
  (`close_thread_tab`), as the web's `closeLayoutThread`.
- A project's thread that is gone from the list loses its tab, except the last one.
- The client follows several threads: `Action::OnScreen(threads)`, answered in
  `View::beside` by id; `DetailsOf` and `LoadOlderOf` name the thread. The app does
  not send them yet.
- Not built: panes side by side, dragging, "Split right" and the other entries of
  the menu that need a second pane, several selected tabs, surfaces (diff, terminal, file, browser) and pages as
  tabs, the launcher's rows for them, "No project" in the launcher, the parent's
  back link.

For whoever builds the panes (the plan is in the team's notes; a trial of the
move compiled on Dec 23 with 15 one-line repairs, all of them a field of the
pane borrowed mutably beside another field of `Main`):

- `struct Pane` with `Main: Deref<Target = Pane>`, so that `main.draft` stays as
  it is written. In it: `view`, `selected`, `rows`, `revision`, `open`, `draft`,
  `notice`, `cards`, `asks`, `asking`, `advance_at`, `conversation`, `turns`,
  `quotes`, and `commits.checkout`. `quotes.environment` is the server's: a new
  pane needs it too. `revision` starts at another number in each pane, as it does
  for each server, because rows are keyed by it.
- Everything else stays in `Main`. What is kept by thread (`field`, `places`,
  `right`, `terminal`, `drafts`, `forks`) can, because the layout never holds a
  thread twice: opening it again goes to its tab. So one thread never has two
  drafts either. `pages` and `find` stay as well.
- In `View`, `connection`, `shell`, `catalog` and `branches` are the server's.
  `app/settings.rs` writes `view.catalog`: that has to reach every pane.
- The current pane is changed by one function that puts the old one back. An
  answer runs with the pane that asked. If that is gone, it runs with an empty
  one that is thrown away. If it shows another thread by now, `notice` is taken
  out before and put back after, and what was said goes to `notify` with the
  thread. `put_back` looks for the pane that shows the thread, else writes to
  `drafts`, where it must join what is there and not replace it, as it does now.
- A stream is not a pane's: configuration, clones, browser and device events are
  asked for by whichever pane is there first and must outlive it. Only the
  status of the folder and the setup are a pane's, and end with it.
- `poll` has one timer for each pane: `advance_at`. `next_change` needs the least.
- Presses: `El::handlers` and `El::children` are public (hidden in the docs), so
  one walk over a pane after it is drawn can wrap every handler with the pane's
  id, the screen reader's and a late one included. The rows of `virtual_rows` are
  built later: the walk belongs into its row function too. Not tried yet.
  `Tx::key_context_value` follows the focus, not the press, so it does not do.
- What a pane without the keyboard puts into `layer` (menus, popovers) can be
  thrown away: menus stay in `Main` and are the keyboard's.
- `browser` and `devices` hold one shown page and one shown device (`live`, `area`,
  `typing`, `address`; `live`, `room`): each pane needs its own as soon as the
  panel is drawn twice.

## What is missing

See "Against the web app" in [`../native.md`](../native.md).
