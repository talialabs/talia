# talia-server

The binary `talia`. It knows nothing about threads: what it can do is the list
in `src/features.rs`.

## Adding a feature

One line in `features()`, one dependency in `Cargo.toml`. The test
`the_features_fit_together` says what is missing or claimed twice. A service
that somebody `needs` and nobody provides stops the start with both names; so
does a method the contract does not have, or has as the other kind.

`talia-auth` is not in the list yet, so without `TALIA_TEST_SESSION` the server
does not start ("/ws needs … SessionCheck").

## What exists

- **Start** (`run.rs`): folders; the store, which takes the ownership lock and
  migrates; the listener as soon as the lock is known to be held; the features;
  the phases up to Welcome; `server-runtime.json`; the Background phase.
- **Requests** (`front.rs`): during a migration a 503 with
  `{status:"starting", migration}` or a page; during the phases they wait, as in
  upstream, which keeps commands out until Recover is done.
- **Methods** (`methods.rs`): for each of the 281 methods, decode the payload
  with `talia-schema` (a misfit is a defect in upstream's words), authorize,
  call. **`RpcRequest::payload` is the decoded value**: a handler need not decode
  again. Decoding twice does no harm (tried on the 1207 recorded payloads that
  decode).
- **Stop** on SIGTERM (exit 0) and SIGINT (130): sockets close with 1001, stop
  hooks run, the hooks' token is cancelled, the store closes. A second signal
  ends the process at once. Exit 78 when another server has the folder.
- `reclaim_free_pages` and `owns_database` at the store's intervals.
- `Env` (real clock and ids), `Store` and `ServerOptions` as services.

## Seeing what a client misses

The server logs, once per method, `missing`; and each `refused`, `failed` and
`defect`, with target `methods`; and at the end one line with all missing
methods and how often they were called. `RUST_LOG=methods=debug` adds every call.

`tests/it` starts the binary in a temporary home. `boot.rs` makes the web app's
first calls with its payloads and prints a line per method; it passes while a
method is missing and fails when a built one answers wrongly:

    scripts/heavy cargo nextest run -p talia-server --no-capture boot

`first_turn.rs` goes the main path with a scripted `claude` (the program
`fake-claude` of this package, `tests/programs/`). It fails on every refusal,
failed effect and warning that `KNOWN_GAPS` does not name. `defaults.rs` lists
the port methods whose service still keeps the trait's default. One test uses
the installed `claude` and runs by hand only; `TALIA_TEST_CLAUDE_CONFIG_DIR`
names the folder with the login, and nothing else of its owner is loaded.

By hand, with the web app (`scripts/build-upstream-web.sh` prints its folder):

    talia serve --base-dir <tmp> --port 0 --static-dir <web>

`TALIA_TEST_SESSION=<secret>` replaces sign-in for whoever sends
`Authorization: Bearer <secret>` or `?wsTicket=<secret>`; loopback only.

## Where it differs from upstream

- `--base-dir` is required and `T3CODE_HOME` is not read: a shell of an agent has
  it set to a live server's home. To be lifted when talia is ready for real data.
- When the ownership lock file is replaced the server stops; upstream logs an
  error and goes on.
- `--port 0` takes a free port; `--static-dir` is talia's own.
- The automatic port is tried only on the address to listen on, not on the other
  loopback family.
- `server-runtime.json` has no `serverVersion` and no `managedPolicy`.

## Missing

- `--mode desktop`, `--dev-url`, `--bootstrap-fd`, `--lan`, Tailscale: refused by
  name. No subcommands but `start` and `serve`.
- CORS and response compression for HTTP (T22).
- The login shell's `PATH` (upstream's `fixPath`): a `claude` that only the
  shell's profile puts on `PATH` is not found.
- Log and trace files; the check for servers older than the ownership lock.
- Migrations are not interrupted by a signal; a second one ends the process.

## Proof

`tests/upstream/record.sh` runs upstream's whole server and records its frames
for an unknown method, a payload that does not fit and an interrupted stream,
its folders and file modes, and its exit codes. `start_stop.rs` compares. A
method nobody has built has no counterpart upstream; its frame is compared with
that of another defect.
