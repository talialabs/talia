# talia-recovery

After a stop, a crash or a restart no thread looks as if it still ran, and each takes the next message
(`ProviderRuntimeRecoveryService.ts` 259-1316, `RestartContinuation.ts`, `Orchestrator.ts` 3941-4034).

| File | |
|---|---|
| `lib.rs` | `Recovery`: `recover`, `prepare_for_shutdown`, `reconcile`; the feature |
| `reconcile.rs` | what a thread's records become: runs, turns, requests, tools, sessions |
| `continuation.rs` | which cut-off run would be carried on, and which prompt is sent again |
| `carry_on.rs` | goes on with it |
| `work.rs` | the background work that was lost, for the run that has to tell the agent |

## Its place in the server

Between `SessionsFeature` and everything that runs turns, **the engine included**. The feature
announces `threadRestartContinuation`, by which an older client offers the setting. At a stop
its hook has its turn after the workers and the readers of turns (`talia-server`'s `stopping.rs`). Its hook notes which runs to
carry on, shuts the sessions down, then ends the work. (`talia-sessions` shuts down again afterwards; that
does nothing.) `talia-server` has the line, and tests that kill or stop the real server while a command runs
and a message waits.

## Goes on with a cut-off run

`carry_on.rs` handles `provider-runtime.continue` (`continueRestartedRun`) with a message of the server's own,
which starts the next run. The setting is `continueThreadsAfterServerUpdate`, on by default, also per project.
It says nothing when the user has stopped, archived, settled or snoozed the thread, sent something since, or
has a question to answer. After three starts of the server that each ended in its stop, the turn stays cut
off. The message has an id made from the run's, so doing it twice changes nothing. A run that failed before
its agent took the prompt is tried again after one and three minutes (`talia-cmd-queue`, `ended.rs`).
Afterwards the parent of a delegated task hears of a run that did not go on.

Not upstream's: a turn of an imported thread is left alone while the other server may still run it
(`ImportedWork`): until the thread has an agent session of its own here.

## When only the agent's process ends

`talia-sessions` (`released.rs`, `write_work_note`) stores the lost background work and asks for the same
going on with `cause: "provider_exit"`, if background work was lost. Killed for real beside upstream (Claude
2.1.353, Codex 0.177.3, a local model), both servers do the same:

- In the middle of a turn: the turn fails and nothing goes on, with or without a background command or a
  subagent; what is queued stays queued. Codex notes the lost work on the failed run, Claude does not
  (`finalizeActiveTurnAfterQueryExit` only ends the turn). `continueRestartedRun` takes no failed run.
- After the turn, while background work still runs: the work is noted on the run. The thread goes on once,
  with a note that lists the work, only if some of it was waited for (`isAwaitedWork`). A subagent or a
  workflow always counts, and so does what Codex left running. Claude's command counts only if it is a
  `sleep`, a Monitor or named with `t3_background_wait`; after a plain build nothing goes on.
- Killed again after each such turn: Codex stops after three. With Claude the limit may not hold, in upstream
  too: the CLI that resumes closes the lost command with an empty turn of its own. If that comes before the
  prompt it is a run between two that went on, and the count starts again. Upstream, slower to send the
  prompt, had it every time; here it is chance.

Two things are chance in both servers, and nothing visible was found to depend on them:

- The node of the lost command. The session's release ends the command's item and node, the run's end only
  the item. Whichever comes second finds the item closed, so after the run's end came first the node stays
  `running` for good: nothing sets it later, not even recovery.
- The token usage of Claude's empty turn: "complete" with zeros if its result is read before the prompt's
  turn, "unavailable" if it is dropped (`empty_wake_*` in talia-claude-events).

`parity/scenarios/88-claude-killed.mjs` and `88-codex-killed.mjs` keep this, with the scripted agents.

The rules about such runs are in `talia-rules::restart`. `work.rs` still has its own copy of two of them.

## Works

- Start (phase `Recover`): runs end as cancelled with a notice "Server restarted"; provider turns, tools,
  streaming messages, sessions and native subagents end; approvals expire, questions can still be answered
  by a message; the queue is held; effects that only made sense in the dead process are cancelled, the
  others go back to pending.
- Orderly stop: the same with "Server shut down". If that fails, the next start does it.
- A prompt the agent never got is sent again where upstream does so.
- A thread with a record that cannot be read is logged and stays as it is; the others are ended and the server
  starts (upstream 3be75cfbc, after the pin). A failing database still stops the start. An import has to
  settle every thread, so it calls `recover_all`, which fails at such a thread and names it.
  An effect that cannot be read still stops the start, as upstream's.
- A second pass writes nothing. The exception is upstream's: a prompt that waits to be sent again gets a
  new effect in place of the old one.

## Not built

- `Summary::retired_effects` leaves out threads where only effects were cancelled. It is for the log.
- `prepare_for_shutdown` looks at the threads of `threads_to_recover`, more than upstream's query for it
  returns; the same runs are chosen.

## Proof

`tests/upstream/run.sh` builds 50 states with upstream's own services in Node (the running turn, approvals,
questions, queues, claimed effects, sessions, subagents, delegated tasks), cuts them off on a database file,
and records what upstream's recovery writes at the stop, at the start and at a second start, and that each
thread then takes a message. The tests compare every event, effect and cancellation with ours. The store in
the tests is a fake; `talia-reads` compares `threads_to_recover` and `recovery_records` with upstream itself.

Not compared: states of a real agent; everything is made with a scripted adapter.

## Surprises

- `layerFromPath` starts workers that inherit `--input-type` and refuse to run, so the generator opens the
  copied database with `NodeSqliteClient.layer`.
- Upstream does not store the snapshot of a message that is still streaming. The cases write that record
  as an event.
- A session keeps its status when its thread detaches from it, and only recovery's own query finds it.
