# talia-cmd-queue

The queue of a thread: a queued message starts when the run before it ends
(`Orchestrator.ts:2670-3942`, `4035-4078`, `20033-20146`). `Queue` is the kernel's `QueueControl` and
a reactor on `run.updated`; `CmdQueue` is the feature.

| File | |
|---|---|
| `start.rs` | which queued run goes next, what holds the queue, which conversation it continues |
| `switch.rs` | what becomes of the agent's session under another model (`ProviderSwitchService.plan`) |
| `commit.rs` | the events and effects of the start |
| `fail.rs` | a run that cannot start fails, with the reason in the thread |
| `ended.rs` | the reactor: a run ended |

## Works

- After a run completed, failed or was interrupted, the next message starts, on its own model or the
  thread's current one, in the same or a fresh conversation, after a session restart if the agent
  asks for one. `queue.resume` and `queued-run.start` start it through `start_next_with`.
- The queue is held after a provider failure, for a disabled agent, after a failed worktree setup and
  while the session to replace still has background work. A usage limit only waits. A later completed
  run releases held messages that nobody reviews (agents, schedules).
- A completed run without a checkpoint counts as running until its `checkpoint.capture` effect ends.
  A capture that succeeds repeats `run.updated`; for one that fails the queue waits with
  `Outbox::wait_settled`. The feature's stop hook ends these waits before the log closes; what is
  still queued is then for `talia-recovery` at the next start.
- A start that would leave a conversation a rewind works on waits for the rewind.

## Not built

- `requeue_unread_steers` (does nothing) and `requeue_all_unread_steers`: a message that joined a turn
  (`talia-cmd-message`) and that the agent took but never read is lost with the turn. Messages parked
  for a turn that starts, and notices about dropped ones.
- Commands: promote, reorder, cancel, edit, `queue.resume`, `queued-run.start`.
- Another agent on a started conversation, and an imported thread without a native one: the queued run
  fails with "… is not available on this server yet" (needs the context handoff, T28).
- Messages with a delegated task's result fail the same way. Stale question wakes are not cancelled.
- The mode ceiling of a managed policy does not hold the queue.
- Two instances of one driver never share a conversation. `AdapterCatalog::metadata` has the key now,
  `switch.rs` does not use it yet.
- After a run: retrying a restart continuation, settling delegated deliveries, naming voice threads.

## Proof

`tests/upstream/regenerate.sh` runs `cases.mjs` through `tools/upstream-decide` with `watch`, which
records what the orchestrator writes by itself. The tests replay the events before the queue's own
write and compare every event with its id and every effect. The big read must be the one upstream
made. `talia-server`'s `first_turn` test queues two messages behind a running turn of a scripted
`claude`, stops it, and sees both run. Written from the code, tested only against our own reading: the failed capture, the rewind, the
disabled agent. Not tested: a busy session, worktree setup that failed, pull request wakes.

## Surprises

- `provider-turn.start` of a queued run has a new event id in its effect id, because a run can go back
  to the queue after its first start was cancelled.
- After a run failed at the provider, *all* queued runs are held, also those on another model of the
  same agent, but not when the next one is on another agent.
- A run that waited while a later one started gets a new, higher ordinal but keeps its id.
