# talia-codex-client

Starts `codex app-server` and speaks JSON-RPC with it over its pipes, as
upstream's `packages/effect-codex-app-server` does. It knows nothing of threads,
turns, storage or events, and payloads stay JSON.

## What exists

- `spawn`: a process group of its own, SIGTERM and after two seconds SIGKILL.
  Commands Codex runs lead groups of their own, so whatever still carries
  `TALIA_CODEX_APP_SERVER` in its environment is killed after the app-server is
  gone. (Upstream uses a systemd unit for that.)
- If talia itself is killed (`kill -9`, a crash), a small shell does the same at
  once (`src/watch.sh`), so nothing is left when the next server continues the
  thread. It waits at a pipe from talia that closes only then. Upstream stops
  such leftovers at the next start, through systemd. The shell remembers no
  process ids: it is in the app-server's group, whose number is therefore given
  to nobody else while it runs, and outside of the group only the exact mark in
  the environment counts. All get SIGTERM first and SIGKILL after about two
  seconds, so that a `git commit` can remove its lock. The mark is a new UUID per app-server. A dev server that
  Codex left running with `nohup … &` has the mark too: it ends with a crash of
  talia, as it does when the app-server is closed. So does a tmux server that
  the agent started, with all its sessions. A watcher that somebody kills is
  started again, five times at most.
- `Client`: requests, notifications, and answers to what the app-server asks. The
  reader waits for the handler of each notification, so an answer is never seen
  before the notifications that came ahead of it. A line that is no message is
  skipped; 101 in a row end the session.
- Errors in upstream's words, with the line of stderr that says why.

## Proof

`tests/oracle/regenerate.sh` records upstream's `stderrExcerpt` and
`appendStderrTail`. The wire tests are written after `protocol.test.ts`; the
process tests run `/bin/sh`. `tests/it/crash.rs` kills a real server process
with a scripted app-server that hangs, and has next to it what must go on: a
number that was used again, a second talia, T3 Code's Codex, a person's Codex.

## What is missing

- Upstream decodes every payload with the schemas generated from Codex and drops
  a notification that does not fit. Here whoever reads a payload has to cope.
- The log of the raw protocol, and Windows.
- On a Mac the watcher asks `ps` (`macos.md`). Apple's own programs that left
  the group show no mark there while System Integrity Protection is on, and are
  left alone.
- A command that Codex starts without its own environment (the user's
  `shell_environment_policy`) has no mark. It is ended only as far as Codex does
  so itself.
- A process with the mark in a group of its own that hides its environment, as
  `codex exec` does when an agent starts it in a new session, is not found.
  Upstream's control group has it.
- The shell ends with the group when an app-server ends. A talia killed in the
  moment between that and its own search for the mark leaves what is marked.
