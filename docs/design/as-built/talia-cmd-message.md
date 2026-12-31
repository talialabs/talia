# talia-cmd-message

`message.dispatch`: `dispatchMessage` and the guards around it (`Orchestrator.ts:8550-10463`,
`11024-11573`). `MessageDispatch` is the handler, `CmdMessage` the feature. It only decides; the
engine commits, and checks receipts, mode limits and the mode ceiling before it calls.

| File | |
|---|---|
| `dispatch.rs` | reads the thread, wakes and names it, settles how the message is delivered |
| `start.rs` | the run starts now, or once its workspace is ready (`defer_start`) |
| `queue.rs` | the run waits behind an active one |
| `steer.rs` | the message joins the running turn, or stops it and goes on as the run's next attempt |
| `queued.rs`, `queued/` | what a person does with a queued message: `promote.rs`, `cancel.rs`, `edit.rs`, `reorder.rs`, `resume.rs` |
| `moved.rs` | the run goes on with another provider instance |
| `goals.rs` | which agents run `/goal` themselves |
| `ask.rs` | reads and questions to agents that several of these need |
| `records.rs` | run, attempt, node, scope and message of a new run, shared by both |
| `guards.rs`, `refuse.rs` | refusals: upstream's own, and what is not built |

## Works

An idle thread: first and later messages, attachments and context, title, another model or mode,
snoozed, settled and never visited threads, `/compact` first, `/goal`, a fresh context, a resumed
run, scheduled and agent messages, a deferred start. While a run is active: queueing, the queue's
own model, held queues, the order of agents, a failed worktree setup. The first message of
`thread.create`, when `cx.nested` is called with the message after `thread.created` was emitted.

The feature announces `freshContext`, `inlineMessageContext` (a message's context records are kept
and told to the agent) and `serverResolvedCommandContext`: older clients that see the last send
`deliveryIntent`, `titleSeed` with every message, `thread.model-selection.set` for another provider
and `checkpoint.rollback` without reading the thread first.

Services are all `wants`. Without `AdapterCatalog` or `PolicyResolver` every message is refused.
`Sessions` answers whether a session still has background work, `QueueControl::start_after_rewind`
which queued run goes first, `WorkspaceHolds` whether a worktree is still being set up.

Another provider instance, also on a started conversation or for a turn that restarts there, and the
first message of an imported thread: the kernel port `ContextHandoffs` (`talia-cmd-fork`) says what
becomes of the session and gives the handoff. Without the port these are refused.

A message to a thread whose worktree is being made waits for it before the thread's lock is taken
(`CommandHandler::before_locks`), and is refused when a launch without a message could not make it
(`src/worktree.rs`). Such a refusal is not recorded, as upstream. The failure is only in memory, so
after a restart the message is not refused; upstream's is too.

While a turn runs, the message joins it (`deliveryIntent: "auto"`, what the web UI sends, or
`steer_active`): message and card, then the effect `provider-turn.steer`. An agent that reports what
it took gets a pending card. Instead of joining, the message waits in the queue for a compaction or a
sign-out, behind other agents' messages, for another provider, and in a scheduled task's case for
whatever it would disturb. An agent that cannot take input is stopped and goes on with the message as
the run's next attempt (`provider-turn.restart`), or, if it cannot do that either, the message is
first in the queue. `/goal` stops the turn it changes. A message the agent did not take comes back
(`steerFollowUpOfRunId`) as a queued run behind what was queued before it, unless a Stop reached its
run. An answer to a question (`Decide::preserve_queue_hold`) leaves a held queue held.

`queued-message.promote-to-steer` ("send now", `14078-14404`): the queued run is cancelled and its
message joins the running turn by the same code as a new one. A command, a skill the agent cannot take
mid-turn and a message for a turn that compacts go first in the queue instead; `/goal` and the
compaction case stop the turn too. `queued-run.cancel` (delete, `14492-14555`): a wake also gives up
the results it carried, and all of its cohort when `thread.settle` cancels it
(`Decide::dispose_whole_cohort`). `queued-run.edit` replaces the text, and the files, context and
model when it names them. `queued-run.reorder` moves a run before another or to the end.
`queue.resume` and `queued-run.start` (both in `resume.rs`) end the hold and start the next run, or
the named one, through `QueueControl`. `queued-run.start` refuses a disabled agent when a
`SettingsReader` is there. That an edit to `/logout` needs `providers:manage` is checked in the
`CommandIntake` of `talia-web`, because a handler does not see the caller's scopes.

Every notice the server or an agent writes is taken. One of a command the agent left behind or of a
watched pull request joins a running turn that pursues a goal; a monitor's wake that waits goes on with
the thread's model.

## Refused, "… is not available on this server yet"

- Plans.
- A message to a delegated thread that already gave its result (upstream makes it a new task).

Different from upstream without a refusal:

- `retryOfRunId` is written on a retried message and its card when a client sends it, as the
  redesign's upstream does (6deba9acf3); the pinned one drops it. It reaches the command only
  because `keep_added` (`talia-server`, `methods.rs`) names it. A client that knows it shows the
  message once, so search and thread find leave the second one out (`talia-search`). A message
  retried before the server kept the field has none, and stands twice as it did. Two things differ
  from the redesign on purpose, because a client hides what carries the field: it is kept only when
  the run is one of this thread (`run` in `dispatch.rs`; the redesign believes any id), and
  `queued-run.edit` takes it away when the text, the files or the context change, so that new words
  are seen. The run is not compared with the message it began with: that may be a steer. A retry
  that was not read and is sent again keeps it (`talia-cmd-queue`, `unread.rs`).
- Deleting a wake with the result of a task on another machine does not hand that result to another
  task that shares it (`emitRemoteTaskCompletion`).
- An edit with an `outputSchema` problem is refused only for commands.
- (Built: a declared result is carried into the run that goes on after a restart, a usage limit or a manual
  continue; `output.rs`, checked against upstream by `declared_results`.)

## Proof

`tests/upstream/regenerate.sh` runs `cases.mjs`, `switched.mjs` and `queued.mjs` through `tools/upstream-decide`. The tests compare
every event with its id, every effect and every error. The big read of a decision must be the read
upstream made and is answered with upstream's rows, so a decision that needs a row upstream left out
fails. Goals and answers run `talia-cmd-control`'s handler too. `talia-server`'s `first_turn` sends a
message into a running turn of the scripted `claude`, and there uses every command on queued messages.

Written from the code but not compared: a session with background work, `defer_start` on a thread
that already ran, the resume notice after a usage limit or a missing folder, a queued run whose
provider was removed, `queued-run.start` for a disabled agent, and a turn that restarts on another instance which shares its conversation.

## Surprises

- The latest run counts as waiting while its `checkpoint.capture` effect is unsettled, so a message
  sent right after a turn is queued, not started. This needs `Reads::effect_is_unsettled`.
- A run that is queued names no turn item, and a queued run whose workspace is being prepared gets no
  checkpoint scope.
- One decision emits up to four versions of the thread (visit, unsettle, unsnooze, title); each
  event carries the whole thread as the one before left it.
- Undecodable context records are dropped by upstream's decoder. `talia-contracts` keeps a record
  whose `contextId` breaks the pattern, so it is stored here.
- The kernel says "Orchestration thread X was not found."; upstream says "No orchestration
  projection exists for thread X.". The test allows for it.
- A goal that stops the turn runs `run.interrupt` inside the decision. If that is refused, its events
  are dropped, a warning is logged and the message is queued all the same.
- A refused message with files is an `OrchestratorCommandRejectedError` upstream. The engine makes it
  one, after the receipt; the handler answers a dispatch error.
- Upstream's refusal to steer names `providerInstanceId` literally, not its value.
