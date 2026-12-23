# talia-kiro

Kiro (`kiro-cli acp --agent-engine=v3 --auth-method=cli`) on top of `talia-acp`.
Upstream: `packages/provider-kiro/src/server/`.

## What exists

- The provider list's entry: whether `kiro-cli` is there, who `whoami` says is
  signed in, the account's models with their reasoning levels, and the agent
  picker from `_kiro/config/template`.
- Threads: the agent, the model and its effort are written in that order (also a
  model Kiro has not offered or listed yet); Autopilot only for an unrestricted
  full-access thread; permission cards and answers as Kiro's (no grant that
  outlives a thread is given by policy); reviews of a turn's files; subagents,
  which work on after their turn until Kiro ends their call or Stop does (upstream
  also writes a running one's words so far as its result when a message replaces
  the turn; talia does not);
  the cloud-settings call Kiro makes of its own is left out.
- A message into a running turn is queued with `_session/steer` once Kiro runs
  the prompt. The call ends when Kiro says it read the message (at most 2 s);
  a turn that ends first makes it fail, and the message is then sent after it.
  A Stop or a message that restarts the turn waits for none of this (upstream's
  `steerTurn` takes no permit either): a steer that a Stop overtakes fails, and
  before Kiro ran the prompt it is not sent at all (upstream still sends it). A
  steer Kiro has not answered 2 s after the turn is over is given up; upstream
  waits as long as the process lives, with the thread's next turn behind it.
  A message with files restarts the turn, as upstream. The `[STEERING …]` note
  Kiro's model adds is cut out of the reply (as upstream: from then on also in
  later turns, and a `[` that ends a turn's last piece is lost).
- `/compact` is Kiro's `_kiro/session/compact`, listed as a command; refused
  where the greeting does not list that request.
- A fork at an earlier turn sends the `userMessageId` Kiro gave that turn's
  prompt as `_meta` of `session/fork`, where the greeting says it can; a turn
  Kiro named none for cannot be forked at.
- A Stop sent before Kiro shows that it runs the prompt waits for that, at most
  2 s: Kiro 2.27.1 can drop it.
- Errors: only a prompt's error shows Kiro's own text, as upstream; a session it refuses to open gets the
  general words, or the request to sign in for -32000.
- `tests/oracle/kiro.mjs` records what upstream's own code does with the same
  inputs; `regenerate.sh` writes `data/capabilities.json` and the fixture.

## Missing

- Text generation: upstream's Kiro has none either.

## Elsewhere

`talia-acp` got hooks for Kiro (`session_config`, `owns_option`,
`model_option_arrives_late`, `Runtime::set_unlisted_option`; `native.rs` with
`steering`, `compaction`, `turn_fork` and `prompt_start`, used by
`session/native.rs`), and
`talia-acp-registry` gives out its bounded command runner, its environment and
custom-model helpers and its listener that grants nothing.

## Cursor

talia does not offer Cursor. Upstream runs Cursor through `@cursor/sdk` in a Node
worker, not over a protocol, so there is nothing here to speak to it with.
