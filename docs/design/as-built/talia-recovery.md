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

Between `SessionsFeature` and everything that runs turns, **the engine included**. Stop hooks run in
reverse, so the workers and the readers of turns are done when it begins. Its hook notes which runs to
carry on, shuts the sessions down, then ends the work. (`talia-sessions` shuts down again afterwards; that
does nothing.) The branch `feat/connect-talia-recovery` has the line, and tests that kill or stop the real
server while a command runs and a message waits.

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

The rules about such runs are in `talia-rules::restart`. `work.rs` still has its own copy of two of them.

## Works

- Start (phase `Recover`): runs end as cancelled with a notice "Server restarted"; provider turns, tools,
  streaming messages, sessions and native subagents end; approvals expire, questions can still be answered
  by a message; the queue is held; effects that only made sense in the dead process are cancelled, the
  others go back to pending.
- Orderly stop: the same with "Server shut down". If that fails, the next start does it.
- A prompt the agent never got is sent again where upstream does so.
- A second pass writes nothing. The exception is upstream's: a prompt that waits to be sent again gets a
  new effect in place of the old one.

## Not built

- `cause: "provider_exit"`: upstream also goes on when only the agent's process ended
  (`ProviderSessionManager.ts:1688`). The handler knows the cause, nothing stores it.
- `outputSchema` is not taken over into the run that goes on.
- The usage-limit check of delegated tasks at the start.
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
