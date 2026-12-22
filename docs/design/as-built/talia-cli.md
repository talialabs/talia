# talia-cli: the commands for a terminal and scripts

Upstream's `apps/server/src/cli/`. `talia-server` gives it the clock, the data folder and, for
`project` without a server, the features in its own process (`talia-server/src/offline.rs`).

## What exists

- `thread list, start, send, show, configure`: an MCP client of the running server, as
  upstream's. Exit 2 when the thread waits for an answer, 130 or 129 after a signal.
- `project add, remove, rename`: the server's `/api/projects`, or with no server the same routes
  in this process while it holds the data's owner lock. No worker or provider starts then; what a
  removal leaves to do, the next server does.
- `browser open`: `/api/preview/open` of the server, else this machine's `xdg-open` or `open`.
- `pair`: a new pairing code for the running server, as QR code, address and app link.
- `auth pairing create, list, revoke` and `auth session issue, list, revoke`. A code or token is
  printed to standard output and nowhere else; no command takes one as an argument. Lists have
  neither. `revoke` goes through the HTTP API, of the running server or of one in this process,
  so that what the client has open is closed. They work without a server too.
- What these print, the links, the QR code and the durations of `--ttl` are compared with
  upstream's own code (`tests/upstream/record.sh`).
- Compared with upstream's own commands: `talia-server/tests/commands/record.mjs`.

## How a command gets in

It reads `server-runtime.json`, and asks only a server that holds the owner lock and whose
process lives. It then writes itself a session into that database with the server's signing key
(`talia-auth/src/command_sessions.rs`, what it can do is in its head) and ends it afterwards.

## Missing

- `thread`'s workflow commands, `project`'s other subcommands, `browser setup`, and the other
  command groups. `--completions` and `--wizard`. WSL's browser.
- `pair --tailscale` is refused; `auth connect-device` needs T3 Connect, which talia has not.
- Where upstream prints a thrown error with its stack, talia prints the message.

## What surprised

- Upstream's commands are not a client of an API of their own: `thread` speaks MCP, and they
  make their own session in the database.
- A test session (`TALIA_TEST_SESSION`) has no linked sessions, so `/mcp` refuses a command:
  the command tests sign in for real.
