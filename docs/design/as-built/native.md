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

## What is missing

See "Against the web app" in [`../native.md`](../native.md).
