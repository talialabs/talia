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

## What surprised

- The server leaves the output of commands and tools, and every diff of an
  edit, out of a thread. A row asks for it when it is opened and stops when it
  is closed.
- A message sent while an approval waits declines it: as the answer's feedback
  where the driver takes feedback, else a decline and then the message.
- The colours and carriage returns of output come from the server's own
  terminal screen, `crates/talia-thread-stream/src/command_output`, compiled
  into the client by path. A change there is a change of the app.

- Rune's own drawing of a diagram it cannot draw is the bare source, with no
  head, so the app gives it a renderer of its own. A renderer keeps Rune from
  caching a text, so only a text with a diagram has one.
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
- The web opens on its Limits tab; the native app has none yet and opens on Cost.
- Not built: Limits, the filter of providers, a model's dialog, model prices,
  several environments, keeping the chosen period and metric across starts.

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

## Dictation

`client/src/dictation.rs` and `dictation/` (the calls, the live stream, the
samples, where the transcript goes, the microphone), `app/src/app/dictation.rs`,
`app/src/dictation_view.rs` (the button, the live words, Settings → Voice).
`client/tests/upstream/dictation.mjs` records the web app's own code.

- The microphone is open exactly while the button says "Finish voice input".
  Stopping, sending, another thread, a settings page and a closed window close it.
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
- Not built: entering a provider's key, the rest of the web's voice settings
  (language, dictionary, cleanup, local models), the level line over the field,
  the shortcut, the button's context menu.

## What is missing

See "Against the web app" in [`../native.md`](../native.md).
