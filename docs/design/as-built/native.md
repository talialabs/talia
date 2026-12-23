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

## What runs beside a thread

`client/src/background.rs` has what the web app derives from the thread and
says of it; `app/src/background_view.rs` draws the lines over the message field
with their details and the one Stop (`thread.stop`; there is no stop for one
task).

- The sidebar's row names the tasks only when no run is live; while one is, they
  are derived from the thread's turn items, as the web app does it.
- A backgrounded Claude command's item is "completed", so it prints nothing
  here. Live output was tried with a stand-in scene only.
- Several ending at once reach the web app's pattern as one, and read
  `Background task finished: X" and monitor "Y`. Upstream does the same.
- Missing: "Force stop" for an agent that does not answer Stop, opening a
  subagent from the details, and the fetched output of an ended one.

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

## An agent that waits for something else

An item with no screen here (a card for a secret, a link, a hand-off or feedback, or a kind that is
newer than the app) is a line that says so (`Kind::Unshown`), and one that waits is never folded. The
rowless kinds are named in `thread.rs`; none of them asks the user anything. The list says "Input"
for a waiting secret or link because the server lists those as questions; it lists a hand-off no
more than the web app does. A card's `failure` is words where an error's is an object: reading it as
an object made the whole thread unreadable.

### The secret card

`client/src/secret.rs`, `app/src/app/secrets.rs`, `app/src/secret_card.rs`. What is typed goes one
way: a secure `TextInput` → a `TextEdit` in `Secrets` (no history, nothing copied out, wiped when
dropped) → `Request::save` → `Call::change("secrets.answerRequest").secret()` → the socket. It is in
no draft, notice or log; the call does not print its payload; of a refusal only the server's two
typed errors are shown. A form goes when its card is answered, and all of them when another thread
or server is shown. Not built: values taken from a password manager's reference (the web app's
`SecretSourceSelect`), and pasting into the card from the message field.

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

`client/src/handoff_request.rs`, `app/src/app/handoff.rs`, `app/src/handoff_card.rs`. The card asks
the server which linked machines can take the thread, names the one it is on, and sends nothing
until "Move" or "Not now". A lost answer says the server did not answer and leaves the card as it
was. A session without `orchestration:operate` gets the reason instead of the buttons.

Not built, so hidden: "Link and move" (link from the card), "Add project and move", synced
projects, and the machines' own icons.

### The card of a link to a machine

`client/src/link_request.rs`, `app/src/app/link.rs`, `app/src/link_card.rs`. It gives another
machine to the agents, so: the dialog shows the address the pairing code will go to (scheme and
host) and says this app cannot tell whose it is; the code stands in a masked field with no history
and no copy, goes only into `peerLinks.answerRequest`, is not printed and is never sent again by
itself. The dialog, and the code with it, goes on "Cancel", on a link made, when its card goes and
when another thread or server is shown. A session without `access:write` gets a line.

Not built: picking a machine that is already known, a code minted on a connected machine, and "use
the existing link". The address and the code are typed by hand.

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

## What is missing

See "Against the web app" in [`../native.md`](../native.md).
