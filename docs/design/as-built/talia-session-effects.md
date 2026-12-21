# talia-session-effects

What the server does to a live session after a command was stored.

## What exists

- `Policy`, the `PolicyResolver`: mode, folder, environment and tracked folders
  of a thread's turns (`RuntimePolicy.layerFromProjectStore`).
- `provider-turn.interrupt`: stops a turn, waits up to 2 seconds for its last
  events, then sends `thread.background-work.settle`. An agent that does not
  confirm gets `thread.interrupt.unresponsive` instead. Also stops one of the
  agent's own subagents.
- `runtime-request.respond`: permission answers and questions. When the last
  attempt fails it sends `runtime-request.delivery.fail`.
- `SessionEffects` registers all of it.

## Who ends a stopped run

- Its turn has not started: the decision of `run.interrupt` ends it and cancels
  `provider-turn.start`. No effect of this crate runs.
- Its turn runs: the agent's own last events. If none come, the settle command.
- Its session is gone: it counts as stopped, and the settle command ends it. So
  without a handler for `thread.background-work.settle` such a run never ends.

## What is missing

- `provider-turn.steer` and `provider-session.detach`.
- `provider-session.apply-model-selection` and
  `provider-session.apply-thread-title`: `talia-cmd-thread` emits them and no
  crate handles them.
- Nothing provides `ManagedCeiling`, `InstanceModes`, `ThreadFolders` or
  `ForgeEnvironment` yet. The policy treats them as absent: no managed limit,
  every mode supported, no extra folder or variable.

## What the reads need

`Reads::effect_created_at` (new, answers `NotBuilt` by default): upstream takes
the time a subagent's stop was asked for from the stored effect.

## What surprised us

- An interrupt is sent to a turn that already ended too: only the agent knows
  whether it still works in the background.
- An error text such as "is not active" counts as a successful stop.
- An answer is delivered from a request that is already stored as resolved; one
  still pending is refused.

## Proof

`tests/upstream/record.sh` runs upstream's own services with a scripted session
and records calls, commands and their time into `tests/upstream/recorded/`.
