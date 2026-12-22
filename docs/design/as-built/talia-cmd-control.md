# talia-cmd-control

## What exists

- `thread.stop` (the web app's Stop) and `run.interrupt` (with the server's
  forced form): interrupt what runs, hold the queue, or end what could still
  start a turn.
- `thread.background-work.settle` and `thread.interrupt.unresponsive`, which the
  server sends itself once it has asked an agent to stop.
- `runtime-request.respond`, `thread.user-input.dismiss` and
  `runtime-request.delivery.fail`. A question whose agent no longer waits is
  answered with a nested `message.dispatch`.
- `subagent.stop` (`src/subagent.rs`): a subagent `claude` started is told to
  stop by an effect; a task of the app's own that nothing runs any more is
  cancelled. Any other native subagent cannot be stopped, as upstream.
  Proof: `tests/upstream/subagent.mjs` and `parity/scenarios/49-stop-subagent.mjs`.
- Stop (`thread.stop`, and `run.interrupt` holding the queue) also cancels a
  delegated follow-up whose child thread does nothing and never had a run for it
  (`src/orphans.rs`).
- `Control` is the handler; `CmdControl` registers it.
- Proof: the case files in `tests/upstream/`, their answers in `expected/`;
  `regenerate.sh` rewrites them.

## Force stop

`orchestration.forceStopThread` (`src/force_stop.rs`) is the way out when the
agent answers nothing any more. It ends the thread's provider session with its
processes at once, and the turn ends as interrupted. A message queued behind it
starts next, in a new process. Naming a run that is no longer the active one
gives `superseded` and touches nothing. `threadForceStop` is announced in
`/.well-known/t3/environment`.

- Upstream first kills the systemd scope the agent runs in and then answers
  `killed`. talia starts no scopes, so it takes upstream's other branch and
  answers `released`. The processes are killed all the same, also those in
  groups of their own.
- Proof: `parity/scenarios/14-force-stop.mjs` against upstream, and
  `first_turn/force_stop.rs` in `talia-server`.
- Missing: the MCP tool for it, and the limits for agents that call it.

## What is missing

- Rollback.
- Delegated children. `DelegationHooks::parent_stopped` is called where upstream
  disposes completion reports and cancels idle follow-ups; without it nothing is
  disposed. Upstream's extra `run.updated` for that is left out of two cases.
- `Decide::can_remember_project_approval` is set by nobody (upstream grants it
  to a web session that may write settings). No agent talia has offers a
  project-wide approval yet.
- A queued wake the agent raised itself is cancelled through `queued-run.cancel`,
  so a Stop that holds the queue needs that command registered in that case.
- No case covers: limit recovery, pull request watches, link and secret requests
  under Stop, `thread.stop` on a deleted thread, the forced form of
  `run.interrupt` (its flag is not in the public schema).

## What the reads need

Upstream's `getThreadRecords` filters, as `RecordFilter`, plus
`next_turn_item_ordinal` and `effect_is_unsettled`. Upstream reads an answered
request, and the running turn, with queries of its own; here they are composed
of record reads.

## What surprised us

- A Stop can cancel pending `provider-turn.steer` effects, not only starts.
- The server's own commands after a Stop may change nothing and succeed, but
  `runtime-request.delivery.fail` that changes nothing is an error.
