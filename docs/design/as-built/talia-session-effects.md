# talia-session-effects

What the server does to a live session after a command was stored.

## What exists

- `Policy`, the `PolicyResolver`: mode, folder, environment and tracked folders
  of a thread's turns (`RuntimePolicy.layerFromProjectStore`).
- `provider-turn.interrupt`: stops a turn, waits up to 2 seconds for its last
  events, then sends `thread.background-work.settle`. An agent that does not
  confirm gets `thread.interrupt.unresponsive` instead. Also stops one of the
  agent's own subagents.
- `provider-turn.steer`: a message for the turn that runs, with its chips and
  quoted answers written out (`talia_rules::project_composer_context_for_provider`).
  When the turn has completed or the agent declines, `message.dispatch` queues
  it as a turn of its own; other failures are repeated. Results of delegated tasks are sent only
  while the parent still waits for them, then `notification.delivery.accept`.
- `provider-session.apply-model-selection` and
  `provider-session.apply-thread-title`: only for a live session whose
  `SessionFeatures` say it can. Others get it with their next turn.
- `provider-session.detach`: a thread leaves its session. When a waiting run is to
  take the thread over and the session does not let go, that run fails with a
  message instead of running beside it.
- `runtime-request.respond`: permission answers and questions. When the last
  attempt fails it sends `runtime-request.delivery.fail`.
- `continuations.rs` (`ProviderContinuationService` without delegated results): an
  agent that goes on by itself gets a run. Sends `message.dispatch`
  (`provider-continuation:<message>`, by the agent, from the provider) in order per
  thread, and drops what the agent said when the thread is archived, deleted or the
  run ends without having started.
- `SessionEffects` registers all of it.

## Who ends a stopped run

- Its turn has not started: the decision of `run.interrupt` ends it and cancels
  `provider-turn.start`. No effect of this crate runs.
- Its turn runs: the agent's own last events. If none come, the settle command.
- Its session is gone: it counts as stopped, and the settle command ends it. So
  without a handler for `thread.background-work.settle` such a run never ends.

## What is missing

- Tokens of the MCP server (`McpCredentials`, optional): `provider-session.detach` revokes them when the
  thread is archived or deleted, but no crate gives any out yet.
- Notes of MCP apps (`McpAppModelContext`): a steer carries none.
- Nothing provides `ManagedCeiling`, `InstanceModes` or `ThreadFolders` yet.
  The policy treats them as absent: no managed limit, every mode supported, no
  extra folder. `ForgeEnvironment` is provided by `talia-pull-requests`, which
  hands an agent the GitHub login chosen for its checkout.

## What the reads need

`Reads::effect_created_at` (new, answers `NotBuilt` by default): upstream takes
the time a subagent's stop was asked for from the stored effect.

## What surprised us

- An interrupt is sent to a turn that already ended too: only the agent knows
  whether it still works in the background.
- An error text such as "is not active" counts as a successful stop.
- An answer is delivered from a request that is already stored as resolved; one
  still pending is refused.

- When a steer finds the parent's delivery outdated, it sends nothing to the
  agent but still accepts the delivery.
- A message for an instance that was disabled meanwhile is dropped without an
  error (`ThreadManagementProviderInstanceDisabledError`). Upstream checks this
  before the orchestrator, `Dispatcher` does not, so it is checked here.
- An agent that does not support steering is a failure that is repeated, not a
  new turn. The decision must not send it a steer.

## Proof

`tests/upstream/record.sh` runs upstream's own services with a scripted session
and records calls, commands and their time into `tests/upstream/recorded/`.
