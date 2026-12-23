# talia-cmd-queue

The queue of a thread: a queued message starts when the run before it ends
(`Orchestrator.ts:2670-3942`, `4035-4078`, `20033-20146`). `Queue` is the kernel's `QueueControl` and
a reactor on `run.updated`; `CmdQueue` is the feature.

| File | |
|---|---|
| `start.rs` | which queued run goes next, what holds the queue, which conversation it continues |
| `commit.rs` | the events and effects of the start |
| `fail.rs` | a run that cannot start fails, with the reason in the thread |
| `ended.rs` | the reactor: a run ended |
| `unread.rs` | messages a turn took and never read (`requeueUnreadSteers`, `4229-4392`) |
| `parked.rs` | the second reactor: messages for a turn that was still starting join it once it runs |

## Works

- After a run completed, failed or was interrupted, the next message starts, on its own model or the
  thread's current one, in the same or a fresh conversation, after a session restart if the agent
  asks for one. `queue.resume` and `queued-run.start` start it through `start_next_with`.
- On another provider instance it starts with the handoff that the kernel port `ContextHandoffs`
  (`talia-cmd-fork`) gives, or resumes the same native conversation when both instances share it. The
  same for an imported thread without a native one.
- The queue is held after a provider failure, for a disabled agent, after a failed worktree setup and
  while the session to replace still has background work. A usage limit only waits. A later completed
  run releases held messages that nobody reviews (agents, schedules).
- A completed run without a checkpoint counts as running until its `checkpoint.capture` effect ends.
  A capture that succeeds repeats `run.updated`; for one that fails the queue waits with
  `Outbox::wait_settled`. The feature's stop hook ends these waits before the log closes; what is
  still queued is then for `talia-recovery` at the next start.
- A message that tells of a delegated task's question is cancelled when the question has closed before
  its turn could start.
- A start that would leave a conversation a rewind works on waits for the rewind. If the wait itself
  keeps failing (four reads of the outbox), the start goes ahead and looks there again, as upstream does.
- What settles a child's work besides the end of its run (a task of its own that ends, a provider
  thread that lets go of its last one) is handed to delegation from this queue, so that it comes
  behind what the run's end does, such as the next try of a continuation.
- A message sent into a turn that the agent did not confirm before the turn ended is sent again, as a
  `message.dispatch` of its own (`command:unread-steer:<run>:<message>`), in the queue place it would
  have had. This happens when a run ends, before each message, after a change of a pull request watch
  and at the start of the server (`Phase::RecoverDelegatedTasks`). After a Stop the message is dropped
  and the thread says that its delivery was not confirmed. The commands run under the lock the caller
  holds, through `Dispatcher::dispatch_held`.
- An agent that sent a message into another thread is told when Stop there ended the turn before the
  agent of that thread confirmed reading it (`server:dropped-steer:<thread>:<message>`).
- A thread opened by a voice message is titled again from the conversation once its first run
  completes, unless someone named it meanwhile.
- A message sent while a turn starts waits in the queue with `steerWhenReadyRunId`. When the provider
  reports the turn as running, it is promoted into it, in queue order.

The commands on queued messages are in `talia-cmd-message`.

## Not built

- The mode ceiling of a managed policy does not hold the queue.

## Proof

`tests/upstream/regenerate.sh` runs `cases.mjs` through `tools/upstream-decide` with `watch`, which
records what the orchestrator writes by itself. The tests replay the events before the queue's own
write and compare every event with its id and every effect. The big read must be the one upstream
made. `talia-server`'s `first_turn` test queues two messages behind a running turn of a scripted
`claude`, stops it, and sees both run. Written from the code, tested only against our own reading: the failed capture, the rewind, the
disabled agent. Not tested: a busy session, worktree setup that failed, pull request wakes.

The `unread-*` cases go through the real engine and the real `message.dispatch`, and compare its events
too. Not in a case: a steer that an older server stored without its place, the second try after a read
failed.

## Surprises

- `provider-turn.start` of a queued run has a new event id in its effect id, because a run can go back
  to the queue after its first start was cancelled.
- After a run failed at the provider, *all* queued runs are held, also those on another model of the
  same agent, but not when the next one is on another agent.
- A run that waited while a later one started gets a new, higher ordinal but keeps its id.
