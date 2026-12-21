# talia-cmd-message

`message.dispatch`: `dispatchMessage` and the guards around it (`Orchestrator.ts:8550-10463`,
`11024-11573`). `MessageDispatch` is the handler, `CmdMessage` the feature. It only decides; the
engine commits, and checks receipts, mode limits and the mode ceiling before it calls.

| File | |
|---|---|
| `dispatch.rs` | reads the thread, wakes and names it, settles how the message is delivered |
| `start.rs` | the run starts now, or once its workspace is ready (`defer_start`) |
| `queue.rs` | the run waits behind an active one |
| `records.rs` | run, attempt, node, scope and message of a new run, shared by both |
| `guards.rs`, `refuse.rs` | refusals: upstream's own, and what is not built |

## Works

An idle thread: first and later messages, attachments and context, title, another model or mode,
snoozed, settled and never visited threads, `/compact` first, `/goal`, a fresh context, a resumed
run, scheduled and agent messages, a deferred start. While a run is active: queueing, the queue's
own model, held queues, the order of agents, a failed worktree setup. The first message of
`thread.create`, when `cx.nested` is called with the message after `thread.created` was emitted.

Services are all `wants`. Without `AdapterCatalog` or `PolicyResolver` every message is refused.
`Sessions` answers whether a session still has background work, `QueueControl::start_after_rewind`
which queued run goes first, `WorkspaceHolds` whether a worktree is still being set up.

## Refused, "… is not available on this server yet"

- Anything that joins the running turn: steering, restarting, `/goal` that must stop the turn. The
  web UI sends `deliveryIntent: "auto"`, which steers a running Claude turn, so **a message during a
  turn is refused until T25** unless the user queues it.
- Context for a new run: forks, merge-backs, another provider on a started conversation, imported
  history without a native thread (T28).
- Notifications, delegated results, continuation after a restart or a usage limit, unread steers
  sent again, plans, `outputSchema`, guest messages, compaction before the cache expires.
- A message to a delegated thread that already gave its result (upstream makes it a new task).
- Resuming a run while the thread waits for a rewind or a worktree.
- A message with quotes (`t3-citation:`) of more than about 17,000 characters: upstream measures it
  with the quotes written out, which `talia-rules` cannot do. Shorter ones cannot reach the limit.

Not refused but absent: the caller option `preserveQueueHold`, which answering an asynchronous
question needs.

## Proof

`tests/upstream/regenerate.sh` runs `cases.mjs` through `tools/upstream-decide`. The tests compare
every event with its id, every effect and every error. The big read of a decision must be the read
upstream made and is answered with upstream's rows, so a decision that needs a row upstream left out
fails.

Written from the code but not compared: a session with background work, `defer_start` on a thread
that already ran, the resume notice after a usage limit or a missing folder,
and a queued run whose provider was removed.

## Surprises

- The latest run counts as waiting while its `checkpoint.capture` effect is unsettled, so a message
  sent right after a turn is queued, not started. This needs `Reads::effect_is_unsettled`.
- A run that is queued names no turn item, and a queued run whose workspace is being prepared gets no
  checkpoint scope.
- One decision emits up to four versions of the thread (visit, unsettle, unsnooze, title); each
  event carries the whole thread as the one before left it.
- Undecodable context records are dropped by upstream's decoder. `talia-contracts` keeps a record
  whose `contextId` breaks the pattern, so it is stored here.
- A new provider thread is stored with `contextUsage`, `nativeMetadata`, `goal` and
  `pendingBackgroundTasks` at their defaults; upstream leaves the keys out. Its decoder reads both
  the same, and `talia-contracts` has no form without them.
- The kernel says "Orchestration thread X was not found."; upstream says "No orchestration
  projection exists for thread X.". The test allows for it.
