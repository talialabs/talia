# talia-server

The binary `talia`. It knows nothing about threads: what it can do is the list
in `src/features.rs`.

## Adding a feature

One line in `features()`, one dependency in `Cargo.toml`. The test
`the_features_fit_together` says what is missing or claimed twice. A service
that somebody `needs` and nobody provides stops the start with both names; so
does a method the contract does not have, or has as the other kind.

## What exists

- **Start** (`run.rs`): folders; the store, which takes the ownership lock and
  migrates; the listener as soon as the lock is known to be held; the features;
  the phases up to Welcome; `server-runtime.json`; the Background phase.
- **Requests** (`front.rs`): during a migration a 503 with
  `{status:"starting", migration}` or a page (upstream's `startup.raw.html`, with
  its progress bar and the note on a long step, compared in
  `tests/upstream/page.expected.json`); during the phases they wait, as in
  upstream, which keeps commands out until Recover is done.
- A request's body has 300 s to arrive, else 408 and the connection closes
  (`deadline.rs`, Node's `requestTimeout`). As upstream, an upload over 50 MB
  taken on a direct connection is exempt: `talia-web` lifts the request's
  `talia_app::BodyDeadline`.
- A connection is closed when its first request's head is not whole within 60 s
  (Node's `headersTimeout`; Node answers 408 first, talia says nothing), and when
  the next head is not there 100 s after an answer (upstream drops an idle one
  after 95 s). `serving.rs`, which accepts instead of `axum::serve`: that one
  closes none. It also sets `TCP_NODELAY`, as Node's servers do: without it a
  second small write waits for the client's answer to the first.
- **Strangers** (`deadline.rs`): until something vouches for a request (a session, a
  ticket, the address of an upload, a hook's token, an agent's bearer, a code that
  was good), its body has 15 s instead of 300 and, after the first second, needs one of
  at most 128 places while it is awaited, or it is answered with 503. A sign-in's
  body comes with its head, so it needs none, also while others hold all of them. A
  new route that checks a credential of its own kind calls
  `BodyDeadline::vouch_for`, before it reads the body; without it a slow client gets
  a 408 after 15 s. A handler that takes the body as a parameter has read it before
  any check: a source rule finds those.
- **Open files** (`talia_prims::descriptors`): `serve` raises its soft limit to
  65,536 or to the hard one below that. Node raises upstream's to the hard limit
  (1,048,576 here), which its agents inherit. talia gives agents, terminals, git and
  the scripts it runs the old limit back right after it started them (`prlimit`,
  Linux only; on macOS they keep the larger one). These keep the larger limit
  everywhere: the preview's Chrome, the device helpers (`talia-devices`: hub, `adb`,
  `ssh` and the like), the commands that install and update agents and talia, and
  short programs that talia asks something itself (versions, accounts, the login
  shell's `PATH`). A systemd unit needs no `LimitNOFILE`: that could
  not be more than the hard limit either.
- **Connections** (`serving.rs`): a connection goes by its last request. Those of
  strangers are at most 896 at once (with a lower limit on open files, 7/24 of it),
  and 128 more are kept: whoever comes when strangers hold all of theirs has 3 s to
  send a head, and stays only if it is vouched for; others get a 503. While it is
  so crowded, `front.rs` asks who sends each request before its route, because the
  web app's files ask nobody; the web feature then opens no file for a stranger.
  Whoever has a signed address to read from is a stranger too: it may have been
  passed on, and is valid for an hour. Known connections and sockets are not counted. When
  the kept places are taken as well, the next one waits in the system's queue: a
  flood that comes again and again still makes people wait, but not long.
- **A stranger that does not read** is let go when it has taken nothing of an answer
  for 60 s. "Nothing" is seen in steps of about 64 KB (`TCP_NOTSENT_LOWAT`, Linux;
  elsewhere in steps of what the system buffers). A known connection may stop
  reading, as a paused video does, and so may one that reads a signed address or
  speech as it comes from a file or a provider (`BodyDeadline::allow_pauses_for`). hyper keeps at most 64 KiB each way of a
  connection; a longer head gets a 431 (Node: over 16 KiB).
- **A guest's connection** (`BodyDeadline::vouch_for_guest`) takes none of the
  strangers' places: whoever let the guest in counts it, by a pass the connection
  holds until its next request or its end. It may not stop reading, like a
  stranger's, and is closed when the pass is cancelled, whether anybody reads or not
  and when it is idle.
- **What strangers can still do**: hold all of their 896 places for as long as they
  go on, by reading 64 KB a minute, or by asking for something small every 100 s,
  which is as cheap; a limit on the speed of reading would not change it. Until they
  stop, a browser that is not signed in cannot load the page to pair a new device (it
  gets a 503). A browser that is signed in with its cookie notices nothing. A client
  that signs in with a bearer token goes on working, but the pictures, films and sound
  it shows by a signed address get a 503 meanwhile: those requests cannot carry the
  token. A pairing code sent straight to the server is still taken. Behind a tunnel all of them come from loopback, so
  telling them apart by address is for whatever stands in front.
- **Methods** (`methods.rs`): for each of the 281 methods, decode the payload
  with `talia-schema` (a misfit is a defect in upstream's words), authorize,
  call. **`RpcRequest::payload` is the decoded value**: a handler need not decode
  again. Decoding twice does no harm (tried on the 1207 recorded payloads that
  decode).
  The schema drops what upstream does not know, without a word. `keep_added`
  puts back what talia's app sends beyond it. Whoever adds a field to a request
  names it there, in `native/crates/contract/src/additions.rs` and in
  `tests/added_fields.json`: the app's tests refuse a field that is not in the
  second, the contract's tests one that is not in the third, and the test in
  `methods.rs` one that does not come through.
- **The public tunnel** (`tunnel.rs`, `talia-tunnel`): what arrives through it is
  told apart from this machine's own requests, and every route that is not on its
  list asks for a session first. Who gets in without one, and why:
  `talia-tunnel.md`.
- **`--lan`** (`private_network.rs`, upstream's `startupAccess.ts`): without a
  `--host` of one's own the server listens on 0.0.0.0 and closes, before a byte is
  read, each connection whose near or far end is not loopback or a private range of
  IPv4 (LAN, tailnet, CGNAT; not link-local), logged at most once a minute. The
  address printed for other devices is the first such one of the interfaces that
  are up and not virtual, the tailnet's last; of several on one interface the
  lowest, not the kernel's first as upstream. A test of the whole only comes from
  this machine. Upstream's service launcher, which turns it on by itself, is not
  built.
  `--lan` without a named host also reaches `talia-config`, so a cloud machine's
  private network is not offered to other devices.
- **`--tailscale-serve`** (`talia-tailscale`): once ready, `run.rs` starts
  `Serving`, which publishes with `tailscale serve` (another live server's route is
  left alone, a dead one is taken, repaired every 30 s) and on the way out turns
  off only the route that still leads here. The https address is one more of the
  config's `directEndpoints` while it answers as this server, and the address
  `serve` prints; the print waits for it (five tries, a second apart).
- **The port at home** (`home.rs`), off at first: while `talia-connect` says so (`HomeWish`), the server listens at its
  port on this machine's private IPv4 addresses and its tailnet address too, looks every five seconds which these are, and
  tells them (`HomeDoor`). By which listener a request came decides (`ViaHome`), nothing that is in it. `home::guarded`
  lets only what `is_open` lists through without a session; a new route is closed there without being named, and a test
  goes through all of them. The two routes that link the machine with an account are refused, whoever asks: plain HTTP can
  be changed on the way. Shutting it ends every connection that came to it, sockets too, half a second later, so that whoever
  pressed there gets the answer. It is not possible for a server that was told where to listen (`--host`, `--lan`,
  the desktop app, `dev`, a test session). Upstream (5c265eea1, newer than the pin) opens the like with every link, for
  everybody who is paired.
- **Stop** on SIGTERM (exit 0) and SIGINT (130): sockets close with 1001 while the
  stop hooks run, the hooks' token is cancelled, the store closes. A second signal
  ends the process at once. Exit 78 when another server has the folder.
  The order of the hooks is a table (`stopping.rs`), not that of the features:
  most run side by side; what gives the agents work ends first, then the workers,
  then the agents, then what the agents used. After 4 s nobody waits any more,
  because the desktop app kills its server after 5 s and the store has to be
  closed by then. A hook past its time goes on beside the rest and is named in the
  log, as is each that took longer than 500 ms. An agent that ignores `SIGTERM` is
  then left to the watcher in its process group, which kills it.
- `reclaim_free_pages` and `owns_database` at the store's intervals.
- `Env` (real clock and ids), `Store` and `ServerOptions` as services.
- **The login shell's `PATH`** (`login_path.rs`, upstream's `os-jank.ts`): before
  the log starts, the server asks the login shell for `PATH`, `__MISE_DIFF`,
  `FNM_MULTISHELL_PATH` and `JAVA_HOME` and, if they differ, runs itself again
  with them (nothing may change its own environment without `unsafe`), marked
  by `TALIA_LOGIN_PATH_READ` so it asks once. A shell that says nothing in 5 s
  is asked once more for 20 s. Not compared with upstream by a run, and macOS
  (`launchctl`) is not tried.
- **`PATH` read again** (`path_reread.rs`, upstream's
  `refreshPathFromLoginShell`): a provider refresh and source control discovery
  ask the user's own shell once more (`PATH` and `FNM_MULTISHELL_PATH`, 5 s),
  each keeping its answer for 10 s; calls at once share one shell. A shell that
  fails, is late or names no `PATH` changes nothing. Compared with upstream's
  function on `tests/login_path/cases.json` (`record.sh`).
  - *How.* Every part of the server took its copy of the environment at the
    start and the program cannot change its own, so `PATH` is taken up with 32
    names that lead nowhere, `<state>/talia-login-path/<pid>/0`-`31`, and a
    folder found later is linked at one. Nothing that looks a program up or
    starts one had to change. The first 16 are ahead of all folders, the rest
    after those the shell named at the start. A state directory with `:` in its
    path gets none.
  - *Unlike upstream.* Folders that were there at the start keep their order, and
    a new one the profile puts between two of them comes after the shell's; the
    start's own fnm folder stays, behind the new one. At most 16 new folders a
    side. Relative entries are not taken. A program found there is reported by
    the path through the link. Programs already running find the new folders
    too, installed agents included.
  - *Keeps the start's value:* `__MISE_DIFF`, `FNM_MULTISHELL_PATH`,
    `JAVA_HOME` and `T3CODE_FEATURE_FLAGS` (the variables of a running program
    stay). macOS is not tried.

## A packaged server

- **Trace file** (`tracefile.rs`): `<state-dir>/logs/server.trace.ndjson`, one
  record for each call of a client with how long it took and how it ended
  (`ws.rpc.<method>`, a failure as its tag and message with secrets cut out,
  never the payload), 10 MB and ten older files, 0600. After ten minutes of a
  walk the newest file is often a new one, and most of it is the web app's own
  spans: whoever looks for a call reads all eleven, as the page does. A file
  that was removed, or put aside by another server, is made again at the next
  record. The diagnostics page's own calls are left out, as upstream leaves
  them. What the server logs while it answers a unary call (info and up) is an
  event of that record; a warning or error from anywhere else is a record of its
  own, named after the module. So the page's warnings and errors are filled. The
  lines that say a call failed are
  left out, the record says so.
- **Log file** (`logfile.rs`): `<state-dir>/logs/talia.log`, info and up whatever the
  terminal shows, rotated as upstream's sinks are (`.1` newest), five files of 10 MB,
  0600.
  The way in goes to standard output only; secrets are cut out of each entry by
  pattern, which catches the usual shapes and not every possible one. Panics are in it.
- `--version` and the first log line: the `VERSION` beside the program (`version.rs`).
- The program's folder and `--static-dir` are resolved through links once, so
  `scripts/install` can switch the `talia-app` link under a running server.
- The store copies the database before it migrates it (see `talia-store.md`).

## Seeing what a client misses

The server logs, once per method, `missing`; and each `refused`, `failed` and
`defect`, with target `methods`; and at the end one line with all missing
methods and how often they were called. `RUST_LOG=methods=debug` adds every call.
`talia methods` (`listing.rs`) says the same without a server: every call of the
contract as built, placeholder or missing.

`tests/it` starts the binary in a temporary home. `boot.rs` makes the web app's
first calls with its payloads and prints a line per method; it passes while a
method is missing and fails when a built one answers wrongly:

    scripts/heavy cargo nextest run -p talia-server --no-capture boot

`first_turn.rs` goes the main path with a scripted `claude` (the program
`fake-claude` of this package, `tests/programs/`). It fails on every refusal,
failed effect and warning that `KNOWN_GAPS` does not name. One test uses
the installed `claude` and runs by hand only; `TALIA_TEST_CLAUDE_CONFIG_DIR`
names the folder with the login, and nothing else of its owner is loaded.

`tests/web/walk` goes through the real, unmodified web app in a headless browser,
step by step, on talia, on upstream (`--upstream`) or with the installed `claude`
(`--real-claude`), and ends in PASS or FAIL. Its head says what it takes and leaves.
`--web <directory>` serves another build of the web app. The redesigned one has some
controls elsewhere: `--look redesign` takes the second set in `LOOKS` (`steps.mjs`),
and a step uses `LOOKS` when a control differs. `--dark` and `--size 390x844` change the
window; a narrow one gets the steps marked `small`.
Every step passes on upstream; a new one belongs in `steps.mjs` once it does. The one
exception is "every settings page", which is about talia's gaps: it opens each settings
page with a second account, and fails on a text of loading or of a raw error, and on a
missing call that its list does not excuse with a reason. With
the real agent, `real-claude.mjs` stands between server and CLI and kills the CLI if
an MCP server, a plugin that does not ship with it, a hook, another model or another
command turns up. It sees a command when it is asked for, so it detects and does not
prevent.

T3 Code marks its Claude CLI with `T3CODE_CLAUDE_CLI` and kills what still has the marker when
the CLI ends. `shell.rs` runs talia again without it, `T3CODE_*` and the variables of the
agent's thread, and, marker or not, without the `T3_ACP_MCP_*` of an ACP agent's. Where T3 Code runs agents in systemd scopes it sets no marker and stops the
whole scope: talia cannot leave that, so `docs/running.md` gives it a tmux server of its own.

How to run talia for use: `docs/running.md`; `scripts/package.sh` builds the folder and
`scripts/acceptance` takes both walks, scripted and real, on exactly the files in it.
Between them it walks an imported home (`--imported`): upstream's server and the
scripted agent make it once per pin (`talia-import`, `tests/home/make`), the
package's `talia import` copies it, and the walk opens an old thread, goes on in it,
takes that back, is refused the files in an old worktree, starts a thread in a worktree and restarts. Both walks close and
open the lid on a page in the middle of a turn.

The real agent stands behind a guard (`real-claude.mjs`), which stops it when anything of
the user's setup turns up. It lets through the server's own MCP server and one request
for a thread's title. That one asks for `claude-haiku-4-5`; the CLI uses the walk's model
beside it.

`TALIA_TEST_FIRST_PORT=<port>` is where `talia connect` begins to look for a port for
a new service, for the tests on a machine whose talia is in use.

`TALIA_TEST_SESSION=<secret>` replaces sign-in for whoever sends
`Authorization: Bearer <secret>` or `?wsTicket=<secret>`; loopback only.

## Where it differs from upstream

- Data is in `~/.talia` and `T3CODE_HOME` is not read: a shell of an agent has it set
  to a live server's home. The first port tried is 4773, not 3773, so that talia
  never sits where the clients of an installed T3 Code connect.
- The token is printed to standard output only and never logged.
- A start that finds the data held, and no `server-runtime.json` of a process that runs, waits for it, for 10 s at most:
  the server before has just ended (`before.rs`). Upstream gives up after 250 ms. A process that began after the record
  was written is another one with the same number. Nobody may count such starts to know the time: the app goes by three
  minutes, systemd does not try again after 78, launchd tries for ever, the app's script over SSH starts one and looks
  at it for a minute.
- When the ownership lock file is replaced the server stops; upstream logs an
  error and goes on.
- `--port 0` takes a free port; `--static-dir` is talia's own, by
  default the folder `web` beside the program.
- The automatic port is tried only on the address to listen on, not on the other
  loopback family.
- `server-runtime.json` has no `serverVersion` and no `managedPolicy`.
- `--log-websocket-events` logs what upstream's logger does (despite the name: each HTTP
  request, by method, path and status). Left out, by route as upstream does: a
  webhook's token and all of a signed address (assets, uploads); besides those,
  any part of a path over 48 characters.

- **`--dev-url`** (`VITE_DEV_SERVER_URL`): browsers that ask under a loopback name
  are sent to the development server, others get the files (503 with a page that
  reloads until there are any); its pages and `T3CODE_DEV_ALLOWED_ORIGINS` may
  send their cookie (CORS with credentials, `talia-web/src/dev.rs`); data goes to
  `<base>/dev` unless `--base-dir` is named; the cookie, the 24 h pairing code,
  `server-runtime.json`, the ChatGPT return address and the logger follow
  upstream. Upstream's config has no `devUrl` field that the app reads.
  Only `http` and `https` are taken: the origin of anything else is `null`, which
  any sandboxed page can claim.
  Not built: with the data in `<base>/dev`, `talia pair`, `talia browser` and the
  other commands do not find the server (they look in `userdata`), so its
  terminals get no `BROWSER` of talia's; upstream's replay agent for UI checks.
- **`--mode desktop` and `--bootstrap-fd`**: for a desktop app that starts the
  server. talia ships no such app and upstream's desktop app starts its own
  bundled server, so this is for a wrapper of talia that does the same.
  `bootstrap.rs` reads one line (1 s), `talia-auth/src/desktop.rs` checks the
  credential (a derived one in three windows of 12 h, or the one handed over for
  24 h) and answers `/.well-known/t3/desktop-readiness`; a token exchange ends the
  app's earlier bearer sessions; the server stops when its parent is gone.
  Differences: an empty secret lets nobody in; in `--mode web` the line's secrets
  are ignored; the descriptor's channels for telemetry, the preview browser, app
  updates, the resource monitor and OTLP are not read; the config does not say
  `serverSelfUpdate: desktop-managed` (talia has no self-update). Descriptors 1
  and 2 are refused.
  The descriptor is closed once taken (0 becomes `/dev/null`), so no program the
  server starts has it. A socket, which Node and Electron make for a `stdio`
  pipe, is taken with `pidfd_getfd` (Linux; some container filters refuse that
  call). The line is read before the login shell runs; when the program then
  runs again for its `PATH`, the line goes with it on standard input, and so
  does the first parent's id. The login shell's `PATH` is taken up even if the
  line says it is prepared. macOS: not tried.
- `T3CODE_DEV_AUTH_TOKEN` is refused: a fixed credential for anyone who knows it.

## Missing

- Of upstream's other subcommands, `thread`, `project` and `browser open` are
  `talia-cli`'s (`talia-cli.md`).
- Capabilities stay unannounced until they work in the app. Announced: threadStop,
  threadSettlement, threadSnooze, threadPinning, threadPinReorder,
  threadActiveReorder, threadAutoSettleOptOut, threadVisitedTracking,
  projectOrganization, shellThreadFamilies, shellOlderSettled; each by the crate
  that serves it. The log's last line names the methods nobody answers.
- An unbuilt stream stays open and silent, so the app waits instead of retrying;
  it is logged as missing.
- The check for servers older than the ownership lock.
- Migrations are not interrupted by a signal; a second one ends the process.

## Proof

`tests/upstream/record.sh` runs upstream's whole server and records its frames
for an unknown method, a payload that does not fit and an interrupted stream,
its folders and file modes, and its exit codes. `start_stop.rs` compares. A
method nobody has built has no counterpart upstream; its frame is compared with
that of another defect.

`named_commands.rs` collects every `talia …` that the sources, the docs and the
help name in backticks (also `Around::command` and the blocks to paste in the docs) and asks
the program for each with `--help`. A first word that is no command would be taken
for a folder to start in, so it is refused there. Names without backticks, and those in
`scripts/`, are not seen.
