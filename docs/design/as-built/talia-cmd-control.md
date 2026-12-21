# talia-cmd-control

## What exists

- `run.interrupt` (and the server's forced form): a running turn, a run that has
  not reached the agent, a run whose process is gone, background work, and
  `holdQueue`. It emits `provider-turn.interrupt` with upstream's payload.
- `Control` is the handler; `CmdControl` registers it.
- Proof: `tests/upstream/interrupt.mjs`, answers in `tests/upstream/expected/`,
  `tests/upstream/regenerate.sh` rewrites them.

## What is missing

- `thread.stop`, `runtime-request.respond` and the other commands of T19.
- Delegated children: `DelegationHooks::parent_stopped` is called where upstream
  disposes completion cohorts; without it nothing is disposed.
- A queued wake the agent raised itself is cancelled through `queued-run.cancel`,
  so a Stop that holds the queue needs that command registered in that case.

## What the reads need

Upstream's `getThreadRecords` filters, as `RecordFilter`, plus
`next_turn_item_ordinal` and `effect_is_unsettled`.

## What surprised us

- A Stop can cancel pending `provider-turn.steer` effects, not only starts.
- `allowAlreadySettled` is not in the public schema, so upstream-decide cannot
  send it; that branch is checked against the code only.
