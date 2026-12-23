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
  outlives a thread is given by policy); reviews of a turn's files; subagents;
  the cloud-settings call Kiro makes of its own is left out.
- Errors: only a prompt's error shows Kiro's own text, as upstream; a session it refuses to open gets the
  general words, or the request to sign in for -32000.
- `tests/oracle/kiro.mjs` records what upstream's own code does with the same
  inputs; `regenerate.sh` writes `data/capabilities.json` and the fixture.

## Missing

Each is said to the app as not possible, so none is offered and then fails:

- Steering a running turn (`_session/steer`): a message into a turn restarts it.
- `/compact` (`_kiro/session/compact`): the command is not listed.
- Forking at a turn (a whole thread can be forked).
- The wait before a cancel sent right after a prompt, which Kiro 2.27.1 can drop.
- Removing the steering note from the reply (nothing is steered).
- Text generation: upstream's Kiro has none either.

## Elsewhere

`talia-acp` got four hooks for Kiro (`session_config`, `owns_option`,
`model_option_arrives_late`, `Runtime::set_unlisted_option`), and
`talia-acp-registry` gives out its bounded command runner, its environment and
custom-model helpers and its listener that grants nothing.

## Cursor

talia does not offer Cursor. Upstream runs Cursor through `@cursor/sdk` in a Node
worker, not over a protocol, so there is nothing here to speak to it with.
