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
| Model, effort, access, branch | `server.getConfig`, `vcs.listRefs`, `vcs.switchRef` | `client/src/catalog.rs`, `app/src/choose.rs` |

## What surprised

- The server leaves the output of commands and tools, and every diff of an
  edit, out of a thread. A row asks for it when it is opened and stops when it
  is closed.
- A message sent while an approval waits declines it: as the answer's feedback
  where the driver takes feedback, else a decline and then the message.
- The colours and carriage returns of output come from the server's own
  terminal screen, `crates/talia-thread-stream/src/command_output`, compiled
  into the client by path. A change there is a change of the app.

- A queued message is not a turn item: the list comes from the runs that wait
  and their messages.
- Rune reads only text from the clipboard, so a pasted picture is read with
  `arboard`. On a Mac, Command-V may go to the Edit menu before the field sees
  it: nobody has tried.

## Keys and the menu bar

- With ⌘ or Ctrl a keyboard gives a letter as `Key::Command`, not as text. A
  shortcut asks `keys::letter` (`app/src/keys.rs`), and its test sends what a
  keyboard sends (`app/tests/it/keys.rs`).
- On a Mac, Rune and winit give the app menu, Edit and Window. `app/src/menu.rs`
  adds Settings, New Thread and View. Its entries let the window take their key
  first, so a key is handled once. Nobody has seen the menu bar on a Mac.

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
  Android emulator's H.264 video, which comes on its input socket, decoded on a
  thread of its own with `rusty_h264` (BSD-2-Clause, pinned: it is young). A
  stream it cannot read, a panic in it or a cut-off stream leaves screenshots,
  one a second, and a line that says why. A Simlock pool has screenshots only.
  None are taken while the window is behind others. A picture equal to the last
  one draws nothing.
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
- Right-click on a row: pin, settle, mark unread, rename, archive, delete.
- Side chats, subagents and workflow steps are in no list
  (`Section::Unlisted`), except while one waits for an approval or an answer:
  the parent's row does not say it yet, as it does in the web app. A deletion
  takes side chats and subagents along (`orchestration.getThreadFamily`, which
  does not name archived ones), and the question says so.
- A worktree is removed only after its own question, and only if
  `orchestration.getWorktreeThreadIds` names nobody who stays, asked again
  after the thread is gone, and without force. No button of a question answers
  until a double click would be over.
- On the desktop, Return on a focused button does not press it unless it has
  `press_on_return`; the dialog's buttons do.
- Not built: snooze, the hover button to settle, "Copy link" and the other
  entries, the menu key.

## Git, editors and pull requests

`client/src/commits.rs` (what is offered, the run of `git.runStackedAction`, its
progress, recorded from the web's own code by `tests/upstream/commits.mjs`),
`app/src/app/commits.rs` and `app/src/git_actions.rs` (the card's buttons, menu,
commit dialog, default-branch question, list of editors), `…/pulls.rs` and
`git_actions/pull.rs` (the card's pull request row and its page in the panel:
reading only).

- The web hides the card's git actions until they are switched on; the native
  app has no such switch and shows them.
- Not built: publishing a repository, cancelling a push, keeping the preferred
  editor across starts; merging, commenting and reviewing on a pull request,
  its diff.
- Of several open links the web names the top of a stack; here the newest wins.

## What is missing

See "Against the web app" in [`../native.md`](../native.md).
