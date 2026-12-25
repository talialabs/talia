# talia-engine

Runs commands, the effects they ask for, and the reactors. Upstream:
`Orchestrator.ts:19306-19872`, `EffectWorker.ts:843-1283`, `ws.ts:3158-3258`.

## What exists

- `EngineFeature`: provides `Dispatcher` and `CommandGate`, the method
  `orchestration.dispatchCommand`, and the start and stop hooks. It needs `Env`,
  `EventSink`, `Outbox`, `Reads` and `Overlay`; it wants `QueueControl`,
  `DelegationHooks` and `CommandIntake`.
- **Dispatcher.** Locks, then the receipt, the mode limit, the queue before a
  message, the decision, the commit, and what the queue does after it. Lock
  order: deletions, imports or intake, parent or source thread, own thread, and
  for archive, unarchive and delete the threads they take along, ancestors
  first. The decision gets those as `Decide::cascade` and must not look for them
  again: it holds no lock for a thread that came later. A
  command runs in its own task once it has its locks, so it ends even when the
  client is gone. A panic in a handler fails that command only and stores
  nothing. A dispatch from inside a decision is an error, not a deadlock.
  `dispatch_held` runs a command under a lock the caller holds, on the caller's
  task: the queue sends unread messages again with it.
- **A person's Stop stays behind the messages sent before it.** A message is read
  for several times before it asks for its thread's lock (the provider, the
  worktree, the parent) and Stop for nothing, so Stop used to overtake it, and the
  message then ran. `Engine::arrive`, called first thing in
  `orchestration.dispatchCommand`, takes the intake lock for messages, for
  `thread.stop` and for a `run.interrupt` that holds the queue. The
  `CommandIntake` in between knows nothing of it: the place waits under the
  thread and the command's id. `before_locks` leaves the place before it waits for
  a worktree, so Stop does not wait for that. It waits two seconds at most
  (`STOP_WAIT`): a document whose upload left no text is read for longer, or a
  parent stays locked, and the agent goes on working meanwhile. Then it leaves the
  line and goes first, and the message can run after it. The Stops of the server and of
  agents do not take the intake: `cancel_task` stops grandchildren while it holds
  the child, for which a message to a grandchild may wait with the intake held.
  Upstream takes only the thread's lock for a Stop (`Orchestrator.ts:19787`) and
  has the same gap whenever one of a message's reads yields.
- A caller's mode limit is lowered to the managed ceiling (`narrowToCeiling`). The ceiling itself
  (`refuseAboveRuntimeModeCeiling`) is not checked here yet.
- **Gate.** Clients' commands wait until `Phase::Welcome`. The ones that came
  early run one by one in their order. After the stop they are refused.
- **Workers.** One claiming loop per lane, one task per attempt. An attempt
  holds a slot (8, 20, 3, 4) for 30 s at most (turns 10 s) and room (16, 64, 3,
  8) until it ends. Five attempts, 100 ms doubled up to 30 s.
- **Reactors.** One subscription each, from where the log stood in
  `Phase::Configure`, so they see recovery's events. A queue per thread, without
  a limit. A broken subscription is opened again after 1 s at the last event.
- **Stop.** The hook closes the gate, drops running attempts and reactors, and
  waits up to 10 s for commands that began. Rows of dropped attempts stay
  `running`.

## For the crates that plug in

- Stop hooks run in reverse feature order. Upstream stops the effect workers
  first, then the sessions, then reconciles. So the engine should come after
  `talia-sessions`, `talia-run` and `talia-recovery` in `features()`. The log
  must be readable when the engine's `Configure` hook runs.
- `tests/it/with_log.rs` runs the engine over the real `talia-log`; everything
  else in its tests uses fakes.
- The engine never calls `reconcile_after_process_loss`; recovery does.
- `StopListener` (wanted): told of every `thread.stop` that was accepted and
  not replayed, whoever sent it, while the thread's lock is still held. It must
  not dispatch from there.
- `EffectHandler`: end soon after `cancelled`. After 5 s, and at the server's
  stop, the call is dropped, so what must not leak needs a drop guard.
- `EffectError.retry = false` is upstream's `cannotSettleRun`: no more attempts.
  Without it, a run's start is retried for ever, because the run would stay in
  `starting`.
- `Outbox`: a lane waits before it claims, so `wait_available` may wake too
  often but must not miss an effect added after its first poll.
- `commit_command` with a plan that has nothing in it stores a receipt with the
  thread's last sequence, and for a known id returns the stored events.

## What is missing

- Metrics and analytics.
- The runtime-mode ceiling. `assertDispatchTargetEnabled` and attachment claims
  are in `talia-web`'s `CommandIntake`; without it a command with an uploaded
  file is refused.
- Usage-limit recovery when a command is repeated, `endRestartLoad` on a Stop
  between two tries of a continuation, worktree retries on Stop,
  `awaitLatestRunCapture`.
- A Stop during a pending restart may change nothing whatever its type
  (`pendingRestartStop`, `Orchestrator.ts:19470`); here only the listed types may.
- The advice sentences for SQLite failures and policy refusals in
  `userFacingDispatchErrorMessage`.
- The internal commands `thread.pull-request-watch.sync` and `checks-reopen`.

## Effects nobody handled (2026-12-22)

Every type in `EffectRequest` against the `app.effect` registrations. These had
none, so each ended `failed` ("... is not available on this server yet"):

| Effect | Planned by | Upstream | What a user notices | Who |
| --- | --- | --- | --- | --- |
| `attachment.cleanup` | thread delete, project delete, an edit of a queued message that drops a file, closing or replacing a guest share | deletes the files | a deleted thread's screenshots and uploads stay on disk | built: `talia-web` |
| `thread-content.purge` | thread delete, project delete | removes the thread's events, rows and effects; leaves a "Deleted thread" tombstone | deleted conversations stay readable in `state.sqlite`, which only grows | built: `talia-log` |
| `preview.cleanup` | thread delete | closes the thread's browser previews | nothing: talia has no previews yet | built as a no-op: `talia-placeholders` |
| `provider-runtime.continue` | recovery after a restart | takes the run up again | a run stopped by a restart stays stopped | T30b |

Upstream also does this without an effect, in its hourly storage sweep
(`storageCleanup.ts`), which talia does not have:

- Checkpoint refs of deleted threads (`refs/t3/...`) are removed from the
  repository. **Deliberately not built**: the user's T3 Code and talia work in
  the same repositories (an imported home), so talia cannot know that a ref
  belongs to nobody, and deleting one loses a diff or an undo in the other app.
- Worktrees of deleted and idle threads (T29), old logs and browser artifacts,
  and pruning of the event log (`ProjectionMaintenance.pruneEventStore`): not
  built.

## Different from upstream on purpose

- A lane has one claimer, not one per slot: the same limits with fewer queries.
- Settling is repeated until it works (100 ms, doubled up to 5 s). Upstream does
  so only for a locked database, and otherwise requeues or fails the effect.
- An effect type no feature registered fails at once.
- The stored error of an effect is the message and its causes, not Effect's
  printed stack.
- A cancelled effect gets 5 s to clean up; upstream interrupts its fiber.

## Not compared with upstream

Endings, delays, the time limit and the client's error texts are checked against
upstream under Node (`tests/upstream/`). Read only, because upstream does not
export them: which commands may change nothing, which locks a command takes,
which refusals are not stored, and when the queue starts.

## What surprised us

- The receipt is read once, under the lock. `plan.md` puts a first look before
  it.
- A failure to read storage during a decision is stored as a refusal, and the
  same id then gets it for ever. `plan.md` says such errors are not stored.
- A refusal is `OrchestratorDispatchError` on the wire. The class
  `…CommandRejectedError` is only for commands that may have claimed files, and
  for a refusal before the locks (`before_locks`).
- A `Cause` is an `Arc` around the error, and is itself the source. To name a
  cause on the wire it has to be unwrapped, or it is told as `Error`.
