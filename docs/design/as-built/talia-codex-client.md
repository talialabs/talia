# talia-codex-client

Starts `codex app-server` and speaks JSON-RPC with it over its pipes, as
upstream's `packages/effect-codex-app-server` does. It knows nothing of threads,
turns, storage or events, and payloads stay JSON.

## What exists

- `spawn`: a process group of its own, SIGTERM and after two seconds SIGKILL.
  Commands Codex runs lead groups of their own, so whatever still carries
  `TALIA_CODEX_APP_SERVER` in its environment is killed after the app-server is
  gone. (Upstream uses a systemd unit for that.) If talia dies, the app-server
  ends because its stdin closes.
- `Client`: requests, notifications, and answers to what the app-server asks. The
  reader waits for the handler of each notification, so an answer is never seen
  before the notifications that came ahead of it. A line that is no message is
  skipped; 101 in a row end the session.
- Errors in upstream's words, with the line of stderr that says why.

## Proof

`tests/oracle/regenerate.sh` records upstream's `stderrExcerpt` and
`appendStderrTail`. The wire tests are written after `protocol.test.ts`; the
process tests run `/bin/sh`.

## What is missing

- Upstream decodes every payload with the schemas generated from Codex and drops
  a notification that does not fit. Here whoever reads a payload has to cope.
- The log of the raw protocol, and Windows.
