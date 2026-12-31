# The native app

A desktop client for talia's server, in Rust on [Rune](https://github.com/anomalyco/rune). It speaks the web app's WebSocket RPC and needs nothing new from the server. `native/` is a workspace of its own: no check of the server compiles Rune.

| Where | What |
| --- | --- |
| `crates/client` | pairing, the session file, the socket with acks and reconnecting, and the shell stream and one thread's stream folded into a `View`. Knows nothing of drawing. Runs on a thread of its own. `requests.rs` is approvals and questions, `output.rs` is what an open row shows, `send.rs` what leaves the message field, `catalog.rs` what it can run with |
| `crates/app` | `app.rs` with `app/` is the state and everything that changes it; `sidebar`, `thread` + `rows` + `printed`, `composer` + `choose`, `approval`, `ask` and `pairing` draw it; `field.rs` is the message field's state; `keys.rs` has the keys of the window; `look.rs` has colours and type; `scenes.rs` has made-up data |
| `crates/testing` | starts the real server with the fake claude under a temporary home |

**How news arrives.** The client publishes immutable `Arc` views and wakes the window. `app::poll` takes them and says whether something drawn changed. Every row carries a version that moves only if its item did, `memo` skips the others, and only rows in sight are built. One timer (`TIME`) wakes the window when an age or a running second changes. Otherwise it draws nothing.

## A new screen or card

1. **Client:** read the wire type into a plain struct in `shell.rs` or `thread.rs` (unknown kinds must not break the rest), with a unit test. A thing to do is an `Action`, sent in `client.rs`. What can go wrong comes back as an `Event`.
2. **State:** a field in `app::Main`, an `enum` if it has steps (like `Phase`), and a method per thing the user can do. Nothing there waits. Drafts and folds live here, not in the view.
3. **View:** a function `(&App, &Main, dark) -> El` in its own file. Parts, corners, words and colours: `docs/design/design-system.md`. Handlers only call the methods of step 2. Give everything pressable a `key`, `role` and `label`: the tests and screen readers find it by them.
4. **Scene:** one entry in `scenes::ALL`; `Server::Scripted` collects the actions. Look at the picture, light and dark.
5. **Tests:** `tests/it/window.rs` for what a press does; `tests/it/server.rs` only if the path to the real server is new.

**A request that only one screen needs** is no `Action` of its own: `main.call(Call::read(method, payload), |main, answer| …)`, `Call::change` for what must not be done twice, `Call::command` for `orchestration.dispatchCommand`, and `main.follow(Follow::always(…), |main, news| …)` for a stream (`app/src/app/calls.rs`, `client/src/client/calls.rs`). Each part of the app has its state and what changes it in `app/src/app/<part>.rs` (`threads`, `changes`, `places`, `settings`, `conversation`), its payloads in `client/src/<part>.rs` and its tests in `tests/it/<part>.rs`.

## Working with little CPU

- Run cargo inside `native/` (two jobs, no debug info), always behind `../scripts/heavy`. Client only: `cargo test -p talia-native-client --lib` never compiles Rune.
- `scripts/pictures <folder> <scene>` builds and draws one scene. `scripts/server-programs` builds the server for the tests with a server.
- Rune's `docs/api-index.md` and `docs/kit-api-index.md` list every method. Search there first: guessed names from CSS or GPUI are usually wrong. `bin/kit-gallery` shows its components.
- `scripts/mac-trial <folder> [session.json]` runs on a Mac and does all of a trial that needs no person: build, `talia.app`, tests, every scene as a picture, frames and memory, and the app at rest with a server (`looks/serve.mjs` starts one and writes the session). It has not run on a Mac yet.
- The macOS app comes from GitHub: workflow "Native app", artifact `talia-mac-arm64`. It is not signed: unpack `talia.zip`, run `xattr -dr com.apple.quarantine talia.app`, open it. In the web UI's settings make a pairing link and paste it. A server elsewhere is reached over `https` (as `tailscale serve` shows it; a link of the hosted web app with `host` works too): its certificate is checked by the system's rules against the system's certificates, with no way to skip that. Pairing codes and tokens go over plain `http` only when the address says `http`.

## Numbers

| | Mac (GitHub's virtual machine, release) | here (debug, no graphics card) |
| --- | --- | --- |
| Memory, thread of 5000 turns in a window | 96 MB resident, footprint 32 MB (a short thread: 83 and 22) | 276 MB at most, 19 of them for the thread |
| Program start to first frame | 0.55 to 0.65 s, the very first start 1.1 to 2.1 s | – |
| A frame while scrolling 5000 turns | 0.5 ms of CPU, 19 of 20 under 1.2 ms (402 turns the same) | 43 ms, 402 turns the same |
| At rest | no frames, 0 % CPU | no frames (tested) |

The app is 48 MB, 22 MB zipped. The Mac's window was partly covered, so its memory may be low by a drawable or two. No measurement with a server attached, and none on a real screen yet.

Building here with two jobs: 4.5 min from nothing (2.5 of them fetching Rune), 5 to 20 s after a change, 4 s a picture; `native/target` 4.0 GB after an afternoon of changes (delete `native/target/debug/incremental` or all of it). On GitHub: Linux checks 4 to 8 min, the Mac app 14 min and at times a long wait for a machine.

## OpenCode's desktop app

Also on Rune. Not usable as a dependency: its views are tied to its own HTTP client, session model, theme and translations, and it pins another commit of Rune. Nothing was copied. We took ideas: virtual rows, folded turns, a streamed tail, explicit states. What we would have wanted to share (Markdown, text area, highlighting, diffs) is in Rune's own `rune-kit-core`, which we use.

## What to know about Rune before deciding on it

- **No stable interface.** No releases, 2956 commits in the week before 2026-12-22, and its README says to pin a commit. Every update is a piece of work with pictures compared. Its documentation is complete and mostly right.
- **Selecting text** across messages works, with rows out of sight too (tested without a window; copying stops at 10,000 rows or 4 MiB). Its Markdown must be told not to be a group of its own (`rows::markdown`).
- **Input fields** are good: they grow with the text, and composing letters works (tested without a window). Setting a new `TextEdit` loses the keyboard, use `replace_text`. `on_edit` must always return a field, hence `App::nowhere`.
- **Accessibility:** roles and names are set and Rune passes them to the system. Nobody has tried VoiceOver.
- **Not tried on a Mac by a person:** the keyboard's input methods, the clipboard, the trackpad, the space for the window's buttons (a fixed 80 points), a second screen.
- **Open upstream and relevant:** a hidden macOS window keeps a full-size drawable (#11441), a 120 Hz window beside a 60 Hz main screen animates at 60 (#11542).

## Against the web app

`native/looks/looks` draws the redesigned web app and this one from the same server and invented threads, lists what differs and writes pages (see `native/looks/README.md`). `native/looks/numbers.json` holds, per scene, the share of differing pixels outside text and the number of texts more than 1 point off; a run that makes one worse fails. The web app is right wherever they differ. What still differs:

- The sidebar has no folder or new-thread button and none of the pages at its bottom (settings, pull requests, usage). Its search also finds words in messages, but matches titles by whole words (the web matches loosely), keeps no list of recent searches and does not mark the words inside the opened thread; the row it leads to is tinted.
- The details panel has no Limits and cannot compact the context. A project action can be added and run, not edited or removed; actions that come from the server's settings or a `t3.json` are not listed, and the terminal of a run shows its output under the row and takes no typing.
- The wrap switch is one block's and is forgotten with the app, as in the web app; the file view does not follow "Word wrap". Of the sites a link leads to only GitHub has its mark, and a link to a file has no chip. Under an answer there is no reply and no read aloud.
- "Lineage" in the card has the parent, forks and context transfers, "Merge back" and "Disconnect agent session". It has no subagent rows or side chats, leaves out archived forks, and is folded only until the app closes. There is no `/fork` command.
- No "Run failed" strip. Tool calls are not grouped.
- The message field sends, steers, queues, takes pictures and chooses model, effort and access; the branch is switched in the details card, and under the field while the card is away. A picture has a name and no thumbnail; only pictures can be attached; the model list holds the thread's provider only; the lists stand inside the field's card.
- Approvals, questions and the output of an open row are there, with these differences: what the web keeps under "More" stands in the row of buttons; struck-through text in output is not drawn; a changed file's diff opens in its row, the web opens its panel; the approval of a push hook, "Why am I being asked this?" and previews of a question's choices are not built; output cannot be dragged larger.
- Code is highlighted by Rune, which knows fewer kinds of words than the web app's highlighter: `self` and constants take the colour of numbers.
- The command palette (⌘K) lists threads, projects, settings pages, words in messages and the actions that exist here, ranked by upstream's own rules. It does not mark the matched words in titles, shows no status or pull request on a thread's row, and what is picked from a search is not remembered for the next ranking.

## The Keychain

Only a Mac app signed with talia's Developer ID keeps its tokens in the login Keychain (service `dev.talialabs.talia.native`, one entry a server, named by its id and address). Every other build keeps them in `sessions.json`, readable by its owner. The app looks at its own signature (`client/src/store.rs`), and where that fails it makes no Keychain call at all. **The team id is not known yet:** until it is written into `TEAM` there, no build uses the Keychain.

`cargo test` uses a vault in memory. Nothing has run against a real Keychain. **The user's checks**, on a signed app, in a macOS account made for this (not the one in daily use):

1. Install signed build 1 and pair two servers. `sessions.json` has empty tokens; Keychain Access shows two entries in "login", with only talia under Access Control.
2. Restart, then install signed build 2: no question from the system either time.
3. Lock the login keychain, start, wait, press Deny: the window still moves, the message names the Keychain, "Try again" works after unlocking.
4. Press Deny while pairing, switching and removing: nothing is lost and the list is true.
5. Start an ad-hoc build on the same home: no question, "Its token is in the Keychain of the signed talia." The signed one opens both again.
6. Remove both servers: no entry of `dev.talialabs.talia.native` is left.
7. Start with an old `session.json`: the token moves and the old file goes.
8. With a temporary `HOME` an ad-hoc build makes no Keychain call. (A temporary `HOME` alone is not known to move a signed app's Keychain.)

## Missing, in pieces for one worker each

1. A new thread: project picker, branch or worktree, first message.
2. The message field's rest: "Run failed · Retry", thumbnails, files that are not pictures, `@` and `/`, editing and reordering what is queued.
3. Sent pictures shown in the conversation; links to files open in the editor.
4. Changed files and diffs per turn, with Rune's `DiffView`.
5. The sidebar's rest: settle, rename, archive, snooze, pins, groups, keyboard.
6. The Keychain in use: a Developer ID certificate, its team id in `TEAM`, and the checks above.
7. What makes it a Mac app: menu, notifications, badge, signing, updates.

Small things known: sending is refused while offline and the text stays in the field, a plan is text without buttons, a subagent is one row. Over SSH, where `ssh -G` fails or takes over 20 seconds, an unknown host key is asked about, also where the person's settings refuse it (`as-built/native-ssh.md`).
