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
- `Control` is the handler; `CmdControl` registers it.
- Proof: the case files in `tests/upstream/`, their answers in `expected/`;
  `regenerate.sh` rewrites them.

## What is missing

- `subagent.stop` and rollback.
- Delegated children. `DelegationHooks::parent_stopped` is called where upstream
  disposes completion reports and cancels idle follow-ups; without it nothing is
  disposed. Upstream's extra `run.updated` for that is left out of two cases.
- An answer that must go into a running turn is refused by `message.dispatch`,
  which cannot steer yet. The test checks what it is asked to send.
- `Decide::preserve_queue_hold` is set while an answer is sent, but
  `message.dispatch` does not read it, so such an answer releases a held queue.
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
