> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 58/72 (80%) of cited lines unchanged, 32% churn in cited files ([drift table](drift.md)). Not yet corrected.

# The commands of daily use that the recordings never send

- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; behaviour observed the same day by running eight scripted scenarios through upstream's replay harness ([`verifier/expected-daily/`](../../verifier/expected-daily/README.md))
- Scope: `orchestration-v2/Orchestrator.ts` lines 2038–2050, 2294–2349, 2386–2482, 3978–4199, 4459–4514, 4713–5160 and 5600–6347 (excerpts of `dispatchThreadMutation`), 6348–6400, 8000–8026, 8290–8520, 10653–10919, 11163–11199, 11298–11605, 11974–12092, 13727–13996, 14866–15010, 15817–15940, 16278–16503, 16555–16882, 17197–17330, 17906–17923, 18790–18900; `ProviderContinuationService.ts` (lines 1–330 of 350); `NotificationMailbox.ts` (full); `ProjectCommands.ts` (full); `packages/shared/src/model.ts` (lines 17–24). In the files that only send a command, the lines cited below and the code around each dispatch were read, not the whole file: `EffectWorker.ts`, `CheckpointCaptureService.ts`, `ThreadSettlementService.ts`, `ThreadLaunchService.ts`, `mcp/OrchestratorMcpService.ts`, `secrets/SecretRequests.ts`, `peer/RemoteDelegation.ts`, `peer/handoff/ThreadHandoff.ts`, `ThreadTitleRegenerationService.ts`, `packages/client-runtime/src/operations/commands.ts`; `packages/contracts/src/orchestrationV2.ts` (the schemas of the commands below); `testkit/OrchestratorV2ProviderReplayHarness.ts` and `packages/effect-codex-app-server/src/replay.ts` (as far as needed to run the scenarios); `mcp/OrchestratorMcpToolkit.integration.test.ts` (lines 80–135, 200–820). The other test files named under "Upstream tests" were located by name and grep, not read.
- Pass: first pass on the senders; the handlers were read in notes 02–04 and re-read here only where this note states a rule

All paths are relative to the upstream repo root. Server source is `apps/server/src/` unless another path is given, and a bare line number means `orchestration-v2/Orchestrator.ts`. **"Inferred"** marks claims not verified by reading code. **"Observed"** marks what upstream produced in the daily key; the file is named.

## Summary

- **Most daily commands are not typed by anyone.** Of the 27 command types a day of use sent, the web client can send 12. The rest come from the server's own workers and from the MCP tools the agent calls. An implementation that only handles what the client can send will stall on the first delegated task.
- **Three of them are not orchestrator commands at all.** `checkpoint.capture` is a receipt written by the checkpoint service, not a command anyone dispatches. `project.create` and `project.meta.update` belong to a separate project command family with its own planner, store and events.
- **Delegation is one chain of seven commands.** `delegated_task.request` creates the child thread and its first run in one command. If the child needs a checkout, `prepared-run.progress` and `prepared-run.release` (or `.fail`) follow from `ThreadLaunchService`. When the child's run ends the orchestrator records the result on the parent, and the continuation worker sends the result back as a `message.dispatch`, which the orchestrator steers into the parent's running turn. The effect worker confirms with `notification.delivery.accept`. Reading the result with `task_status` sends `…completion-delivery.acknowledge`; `task_cancel` sends `…completion-delivery.dispose` and stops the child.
- **Command ids are part of the behaviour.** Every server-sent command has a derived id (table in section 3). Receipts are keyed by them, so a rewrite must derive the same ids to get the same idempotence, and the stored events carry them.
- **The daily key covers 20 scripted command types and 3 worker-sent ones.** Section 4 lists what each scenario showed and what could not be produced.

## 1. Who sends what

Counts are accepted commands in one day of use.

| Command | Count | Sender | Trigger |
|---|---|---|---|
| `thread.visit` | 215 | client, `visitThread` (`commands.ts:755`) | A thread is shown or opened in the UI. |
| `checkpoint.capture` | 178 | `CheckpointCaptureService` (receipt only) | The `checkpoint.capture` effect, queued when a run ends. |
| `message.dispatch` | 169 | client; continuation worker; effect worker | User sends a message; a delegated result is delivered; a steer came too late. |
| `thread.auto-settle` | 73 | `ThreadSettlementService` sweep (`ThreadSettlementService.ts:402, 428`) | A thread has been quiet long enough. |
| `thread.metadata.update` | 53 | client (`commands.ts:787`); MCP (`mcp/WorktreeMcpService.ts:370`, `mcp/ThreadMetadataMcpService.ts:67–78`); `ThreadLaunchService.ts:1001, 1067, 1095, 1324, 1610`; `WorktreeBranchSync.ts:51`; `UsageLimitRecoveryWorker.ts:47`; `Orchestrator.ts:18897` | Rename, branch or worktree recorded, title regeneration requested. |
| `delegated_task.request` | 50 | MCP `delegate_task` (`mcp/OrchestratorMcpService.ts:3222–3250`) | The agent delegates. |
| `provider-session.detach` | 46 | client (`commands.ts:1178–1192`); `releaseFinishedDelegateSessions` (16461); `ThreadDeletion.ts:205` | User detaches; a delegated child finished; a thread is deleted. |
| `prepared-run.progress` | 42 | `ThreadLaunchService.ts:783–791, 1134–1143` | A checkout is being made for a run in `preparing`. |
| `prepared-run.release` | 23 | `ThreadLaunchService.ts:1233–1241` | The checkout is ready. |
| `notification.delivery.accept` | 17 | `EffectWorker.ts:392` | A `provider-turn.steer` effect carrying a delegated result succeeded. |
| `delegated_task.remote.request` | 10 | `peer/RemoteDelegation.ts:392–425` | The agent delegates to a linked environment. |
| `delegated_task.remote.complete` | 10 | `peer/RemoteDelegation.ts:560–590`; `ThreadManagementService.ts:1946` | The remote task ended, or its parent was stopped. |
| `delegated_task.completion-delivery.acknowledge` | 8 | MCP `task_status` and thread read (`OrchestratorMcpService.ts:2215–2245`, `2350`) | The agent read a finished task's result. |
| `thread.create` | 6 | client; MCP; launch | New thread. |
| `secret_request.record` | 5 | MCP `request_secret` (`OrchestratorMcpService.ts:2826–2850`); `secrets/SecretRequests.ts:214–230` | A secret card is shown, then answered. |
| `delegated_task.completion-delivery.dispose` | 4 | MCP `task_cancel` (`OrchestratorMcpService.ts:3340–3360`); `ProviderContinuationService.ts:217` | The agent cancelled a task; the result's target provider is disabled. |
| `thread.background-work.settle` | 4 | `EffectWorker.ts:300–350`; `ThreadManagementService.ts:1615` | A `provider-turn.interrupt` effect succeeded; a forced stop. |
| `thread.stop` | 4 | client (`commands.ts:1026–1042`, when the server advertises `threadStop`); `ThreadManagementService.ts:1996`; MCP (`OrchestratorMcpService.ts:3368, 4097`) | Stop button; stopping a parent's children; `task_cancel`. |
| `project.create` | 3 | `project/ProjectService.ts:646` (client `operations/projects.ts:468`, `cli/project.ts:548`) | New project. Not an orchestrator command; section 2.20. |
| `thread.snooze` | 3 | client (`commands.ts:733`); MCP (`mcp/toolkits/thread/handlers.ts:435`) | Snooze. |
| `thread.link-origin.adopt` | 2 | `peer/handoff/ThreadHandoff.ts:900–915` | A thread moved here from a linked environment is taken over. |
| `thread.pin` | 2 | client (`commands.ts:665`); MCP (`handlers.ts:449`) | Pin. |
| `prepared-run.fail` | 1 | `ThreadLaunchService.ts:1347–1375` | The checkout could not be made. |
| `project.meta.update` | 1 | `project/ProjectService.ts:266, 689` (client `commands.ts:504`) | Project settings changed. Section 2.20. |
| `provider.switch` | 1 | client, when the chosen model is on another provider instance (`packages/shared/src/model.ts:17–24`) | Model picker. |
| `thread.settle` | 1 | client (`commands.ts:657`); `ThreadManagementService.ts:1417, 1459` | Settle button; settle after a run. |
| `thread.title.regeneration.complete` | 1 | `ThreadTitleRegenerationService.ts:90–110` | The title service answered a regeneration request. |

Outbox effects in the same day: `provider-turn.start` 195, `checkpoint.capture` 178, `provider-session.detach` 54, `provider-turn.steer` 29, `provider-turn.interrupt` 4. Detach effects outnumber detach commands because settling a thread and switching provider queue the effect without the command (sections 2.3, 2.17).

## 2. The commands, in order of use

Each entry gives where the command is decided, what it reads, how it is refused, what it emits, and what follows. Rejections are `OrchestratorDispatchError` with the quoted `cause`.

### 2.1 `thread.visit` (4459–4514)

- Reads the thread row only (`projectionStore.getThread`), no transcript.
- Refused: `Thread X is deleted.`; `Thread X visit time T is not a valid timestamp.`
- Emits `thread.visit-recorded {lastVisitedAt, opens?}` if `visitedAt` is later than the stored `lastVisitedAt`, or if `opened` is true. Otherwise nothing: it is one of the command types allowed to produce no event (17906–17923), and is still accepted.
- `opens` is computed by `recordThreadOpen` from the server clock, not from `visitedAt`.
- The event does not copy the thread and does not change `updatedAt`. So a visit never counts as a change for `thread.auto-settle`.
- A related rule lives in message dispatch (8006–8023): the first non-maintenance `message.dispatch` on a thread whose `lastVisitedAt` is null emits `thread.metadata-updated` with `lastVisitedAt` one millisecond before now. A thread that was visited first does not get that event. Observed both ways: `claudeAgent/thread_lifecycle.json` (visited first, no such event) and the other Claude files.
- Observed: two `thread.visit-recorded` events; the first has `opens: {openedAt: 1, score: 1, picks: []}`.
- Upstream tests: `Orchestrator.control-reads.test.ts` and `runtimeLayer.test.ts` dispatch it (found by grep, not read).

### 2.2 `checkpoint.capture`

- Not a member of the command union. `CheckpointCaptureService.ts:285–294` commits events with a receipt whose `commandType` is `"checkpoint.capture"` and whose id is `command:effect:checkpoint.capture:<runId>`. The daily count is a count of those receipts.
- The effect is queued when a run reaches its end (`RunExecutionService.ts:896`, `Orchestrator.ts:14534`, `15482`). The run is held until the capture lands (`holdRunAwaitingCapture`, 2038–2050).
- Observed in every file but one: `checkpoint.captured` twice (the baseline, ordinal 0, and the end of the run, ordinal 1), one `turn-item.updated`, one `run.updated`.
- A stopped run gets the effect too: `RunExecutionService.ts:886–900` queues it for a terminal that is `completed`, `interrupted` or `cancelled`, and `Orchestrator.ts:15479` for a run stopped before it reached its provider. For a run that is `interrupted` or `cancelled` the capture writes the checkpoint, its turn item and a `run.updated` that only adds `checkpointId`; for a run a late Stop caught (still `completed`, or legacy `waiting`, with an interrupt request and no result) it also writes the interrupt result item and settles run and root node as `interrupted` (`CheckpointCaptureService.ts:249–287`, 352–407).
- Observed: a recording that ends with a Stop has no capture (`claudeAgent/thread_stop.json`; the registry key's `turn_interrupt` files). That is the harness, not a rule: `await_thread_idle` waits for the capture only of a run that is `completed` with no checkpoint (`OrchestratorScenario.ts` 227–233), so the scenario ends while the capture's git work is still running. Where something follows the Stop, the capture is in the key: after the next message's own events and before its turn starts in `fx/fx_early_stop` and `claudeAgent/turn_interrupt_restart`, and for child B in `codex/delegated_task.json`.
- Observed: when the turn changed files, the end checkpoint's `files` lists `{path, kind: "modified", additions, deletions}` for an edited, an added and a deleted file alike (`claudeAgent/checkpoint_changed_files.json`). See note 13 for the capture itself.

### 2.3 `thread.auto-settle` (17281–17327), `thread.settle`, `thread.snooze`, `thread.pin` (`dispatchThreadMutation`, 4713–6347)

- **Sender of auto-settle:** the settlement sweep, with id `server:auto-settle:<threadId>:<uuid>` and `snapshotAt` set to the `thread.updatedAt` it saw.
- **Auto-settle rechecks before it acts.** Refused with `Thread X changed before automatic settlement.` when `settledOverride` is not null or `updatedAt > snapshotAt`. Refused with `Thread X has a queued run that may still start.` when a run is queued and the last executed run ended less than `QUEUED_TURN_START_GRACE_MS` (2 minutes) ago. Otherwise it is handled as `thread.settle` under the same command id.
- **Settle** can be refused with `The thread received another run before settlement.` (the client sends `expectedLatestRunId`) and with `Thread X <blocker>` (5027–5040). Note 02 section 2.12 has the full rules.
- **Snooze** is refused with `Thread X has a pending approval and cannot be snoozed.` or `… has a queued run and cannot be snoozed.`
- Observed in `claudeAgent/thread_lifecycle.json`, in order:
  1. auto-settle → `thread.settled` (`settledOverride: "settled"`, `settledAt` now) and `provider-session.detached` with reason `Thread settled.`. No `provider-session.detach` command is involved; the effect is queued by the settle.
  2. `thread.pin` on the settled thread → `thread.pinned` with `settledOverride: "active"`: pinning unsettles.
  3. `thread.snooze` → `thread.snoozed` with `snoozedUntil` and `snoozedAt`.
  4. `thread.settle` → `thread.settled`; the final thread has `pinnedAt: null` and `snoozedUntil: null`: settling clears both. No second detach, the session was gone.
- Observed in `claudeAgent/provider_switch.json`: pin and snooze on a thread that was never settled leave `settledOverride` null.
- **What the sweep sends** (`ThreadSettlementService.ts` 395–432). For a delegated thread (`isDelegatedAppThread`): `snapshotAt` and no `settledAt`, so the thread settles at the time of the command. For every other thread: `settledAt` too, which is `resolveAutoSettlementAt`'s answer, the thread's last activity (or its last snooze wake), not the time of the sweep. The scenario's command has no `settledAt`, so it is the delegated form sent for a thread that is not delegated; `settledAt` "now" in step 1 above follows from that.
- **Commands that change nothing still store an event.** Run through upstream's orchestrator (`crates/talia-core/tests/upstream/commands.mjs`): `thread.settle` on a settled thread, `thread.pin` on a pinned one, `thread.unpin` on one that is not pinned, `thread.unsnooze` on one that is awake and `thread.unsettle` on one already kept active each store their event again, with `updatedAt` and the times they would have set left as they were. A second `thread.pin` does not take the new `orderKey`.
- **Three keys are `null` in the event and absent from its row.** `thread.settle` writes `limitRecovery: thread.limitRecovery`, and `thread.pin` and `thread.unsnooze` write `lastSnoozeWakeAt: thread.lastSnoozeWakeAt`. On a thread that has neither, the value is `undefined`: the event the command returns and the streams publish has `null` (the JSON codec), the row in `orchestration_events` and the thread's row have no such key (`JSON.stringify`), and the next command reads the thread without it. So `limitRecovery: null` appears in the `thread.settled` of step 1 and is gone from the `thread.pinned` of step 2, while `thread.snooze`, which writes a real `null` (5461), keeps the key in every later event. Seen in the scenario's `storedEvents`, which are the published events, and in the rows of upstream's database.
- Upstream tests: `ThreadSettlementService.test.ts` (the sweep).

### 2.4 `thread.metadata.update`

- Decided in `dispatchThreadMutation`; emits `thread.metadata-updated` with the full thread. Note 02 covers the fields.
- Daily use is mostly not renames. The senders are the launch service recording a child's `branch` and `worktreePath` (`<commandId>:workspace`), branch sync, and the MCP worktree tools.
- Effects, seen as outbox rows under upstream's orchestrator: every update that changes the title queues `provider-session.apply-thread-title` (id `effect:<commandId>:provider-session.apply-thread-title`, payload `{title}`), whether or not a session is live; every `regenerateTitle: true` queues `thread-title.generate` (id `effect:<commandId>:thread-title.generate`, kind `regenerate`), also when a regeneration is already pending, and replaces `titleRegeneration` with the new command's. `regenerateTitle: false` and a rename both set `titleRegeneration: null`.
- Every metadata update sets `updatedAt` to now (5632), an update that names no field included: it is accepted and stores an event.
- `regenerateTitle: true` (5627, 6166) sets `titleRegeneration {requestId: <commandId>, startedAt}` on the thread. `ThreadTitleRegenerationService` later sends `thread.title.regeneration.complete` with id `<requestId>:title-complete`; it applies only if `requestId` still matches.
- Observed: a rename sets `titleRenamed: true` (`claudeAgent/thread_lifecycle.json`). A regeneration request followed by `…complete` with `outcome: {status: "renamed"}` sets the title, removes `titleRegeneration` and sets `titleRenamed: false` (`claudeAgent/server_records.json`). The workspace form sets `branch` and `worktreePath` on a child thread whose run is still `preparing` (`codex/delegated_task_worktree.json`).

### 2.5 `delegated_task.request` (10653–10919)

- **Sender:** the `delegate_task` MCP tool. It sets `createdBy: "agent"`, `creationSource: "mcp"`, `parentNodeId` to the parent run's root node, and `completionWake` to `"settled_only"` when the tool was called in `wait` mode, else `"always"`. A worktree strategy is built at 3195–3217. Schema: `packages/contracts/src/orchestrationV2.ts:4138–4154`.
- **Ids are derived from the command id:** the task (and subagent node) id is `derive.delegatedTaskNode({commandId})` and the child thread id is `derive.delegatedTaskThread({commandId})`.
- **Reads** the parent's runs and nodes, and the project of the parent (provider-instance check, note 06).
- **Refused:** `Parent run X is not active.`, `Parent run X is stopping.`, `Parent node N is not part of active run X.`, `Delegated child thread T did not create a run.`
- **Emits, in one command** (observed, `codex/delegated_task.json`): `thread.created` for the child; on the parent `node.updated`, `subagent.updated` and `turn-item.updated` (the subagent card); on the child `thread.metadata-updated`, `provider-thread.updated`, `run.created` (`starting`), `run-attempt.created`, `node.updated`, `checkpoint-scope.created`, `message.updated`, `turn-item.updated`; and `context-transfer.created` with kind `subagent_spawn`, already `consumed`.
- **With a checkout** (`workspaceStrategy`): `run.created` has status `preparing`, carries `workspacePreparation`, and comes with a `command_execution` turn item titled "Preparing workspace". There is no `checkpoint-scope.created` until release. The tool then calls `threadLaunch.prepareRun({commandId, threadId, runId})` (3269–3282), which sends the `prepared-run.*` commands.
- **Effect:** the child's first run is created by a recursive call to `dispatchMessage` (note 03), so a `provider-turn.start` follows as for any message, unless the run is `preparing`.
- The child's user message is the task text with the prefix upstream puts on agent-sent messages (a wire literal; see the transcript in the key).
- Upstream tests: `mcp/OrchestratorMcpToolkit.integration.test.ts` (the Codex replay, `it.live`), `DelegatedChildTerminalRetry.test.ts`.

### 2.6 `provider-session.detach` (6348–6400)

- **Client form:** id `<commandId>:detach:<sessionId>`, reason `client-requested`.
- **Delegate release form** (`releaseFinishedDelegateSessions`, 16461): id `command:system:delegated-task-release:<resultRunId>:<sessionId>`, reason `Delegated task finished.`. It is sent only for sessions whose adapter does not set `supportsMultipleProviderThreadsPerSession`. Codex sets it, so a Codex child's session is kept. This form was not observed (section 4.2).
- **Reads** the thread's provider sessions. **Refused:** `Provider session S does not belong to thread T.`
- **Emits** `provider-session.detached {providerSessionId, detachedAt, reason?}`.
- **Effect:** `provider-session.detach` with id `effect:<commandId>:provider-session.detach:<sessionId>`, executed at `EffectWorker.ts:193`.
- Observed: `claudeAgent/steer_and_detach.json`. The final projection has no provider session left for the thread.

### 2.7 `prepared-run.progress`, `prepared-run.release`, `prepared-run.fail` (13727–13996)

- **Sender:** `ThreadLaunchService`, with ids built on the id of the command that created the run:

  | Step | Command | Id |
  |---|---|---|
  | checkout started | `prepared-run.progress` | `<cmd>:progress:worktree` |
  | checkout made | `thread.metadata.update` (`branch`, `worktreePath`) | `<cmd>:workspace` |
  | setup script started | `prepared-run.progress` | `<cmd>:progress:setup` |
  | ready | `prepared-run.release` | `<cmd>:release` |
  | failed | `prepared-run.fail` | `<cmd>:fail` |

  The setup step is sent only when there is a run and a worktree path (1134–1143).
- **Reads** the run (`preparedRunState`, 13727–13770). **Refused:** `Run X is not awaiting workspace preparation.`
- **Progress** emits one `turn-item.updated`: the preparation item's title becomes "Preparing worktree" or "Starting setup script".
- **Release** emits `checkpoint-scope.created`, `node.updated`, the item as "Workspace ready", and `run.updated` to `starting`. The `provider-turn.start` effect follows, and from there the run is an ordinary one.
- **Fail** takes a failure from `makeProviderFailure` (`class: "validation_error"`, `retryable: false`). It emits `run-attempt.updated` and `node.updated` (failed), the item as "Workspace preparation failed", an `error` turn item, and `run.updated` to `failed`. The parent's task then fails and a `subagent_result` transfer is written, as for any ended child.
- Observed: `codex/delegated_task_worktree.json`, both paths. `prepared-run.retry` (13997) was not exercised. Note 04 section 2.10 describes the handlers and note 06 the launch service's steps.
- Upstream tests: `ThreadLaunchService.test.ts`.

### 2.8 The delivered result: `message.dispatch` from the continuation worker (8290–8520)

- **What starts it.** When an app-owned child's run ends, `finalizeAppOwnedSubagentTask` (16555–16882) writes on the parent: `subagent.updated`, `run.updated` (the run gains a `delegatedCompletion.delivery {generation, messageId, taskIds}` cohort), `node.updated`, `turn-item.updated`, and `context-transfer.created` with kind `subagent_result`. Then `releaseFinishedDelegateSessions`, then `offerDelegatedCompletionDelivery` (2294–2349) puts an offer in the `NotificationMailbox`.
- **Sender:** `ProviderContinuationService` takes the offer and dispatches `message.dispatch` with `dispatchMode: "queue_after_active"`, `createdBy: "agent"`, `creationSource: "server"` and a `delegatedCompletion` field. Its command id comes from the id allocator (`command:fixture:delegated-completion:dispatch:<uuid>` under the test allocator). A failed dispatch is retried after `min(100·2^attempt, 5000)` ms. If the target provider instance is disabled it sends `…completion-delivery.dispose` instead.
- **Refused:** `Delegated completion delivery must be a server-created queued message.`, `… is no longer dispatchable.`
- **Steer conversion** (8400–8445): if every task in the cohort has `completionWake: "always"` and the parent has a running turn that can be steered, the orchestrator handles the message as `steer_active`. The message text is replaced by `delegatedCompletionWakeDetail`.
- **Emits** (observed): `message.updated` and `turn-item.updated` on the parent. **Effect:** `provider-turn.steer`.
- Observed text of the steered message: ``Delegated task <taskId> in child thread <threadId> [completed]:`` followed by the child's last assistant message. On Codex it is the `turn/steer` frame.
- With `completionWake: "settled_only"` no delivery is planned while the parent run is live (note 02 section 2.9). Observed for task B of `codex/delegated_task_worktree.json`, which failed: the parent got the `subagent_result` transfer and no message.
- Upstream tests: `DelegatedCompletionDelivery.test.ts`, `ClaudeAutomaticDelivery.integration.test.ts`, `SteeringCompletion.integration.test.ts`.

### 2.9 `notification.delivery.accept` (17197–17223)

- **Sender:** the effect worker, after a `provider-turn.steer` effect for a message with `delegatedCompletion` succeeded. Id `command:mailbox-accepted:<effectId>`.
- **Decided** in `dispatchNotificationAccepted`, then `acceptDelegatedCompletionDelivery` (2386–2482). It reads the message, its parent run and the unsettled subagents.
- **Emits** `subagent.updated` (the task's `completionDelivery.state` becomes `delivered`) and `run.updated`. If no cohort applies it emits a `thread.metadata-updated` with the unchanged thread, so the command still has an event.
- Observed in both Codex files. In `codex/delegated_task_worktree.json` the task ends as `{state: "delivered", observedByRunId: null}`.

### 2.10 `delegated_task.remote.request` (11298–11450), `delegated_task.remote.complete` (11451–11605)

- **Sender:** `peer/RemoteDelegation.ts`. Request id `command:mcp:<namespace>:remote-delegate:<key>`, with `driver: "remote"` and a `remoteChild` description. Complete id `command:remote-task-complete:<taskId>:<uuid>`.
- The task id is `derive.delegatedTaskNode({commandId})`, as for a local task. No child thread is created here.
- **Refused:** request, `Parent run X is not active.` / `… is stopping.`; complete, `… is not a remote task of thread …`.
- **Emits** (observed, `claudeAgent/server_records.json`): request → `node.updated`, `subagent.updated`, `turn-item.updated`; complete → the same three, completed. No context transfer in either. The scenario used `completionWake: "settled_only"`, so the delivery that note 03 describes after a remote completion was not produced.
- Upstream tests: `RemoteDelegatedTask.test.ts`.

### 2.11 `delegated_task.completion-delivery.acknowledge` and `.dispose` (3978–4199)

- **Acknowledge** is sent when the agent reads a task that is terminal and not yet acknowledged or disposed. `observedByRunId` is the latest active run of the caller's provider instance, or null.
- **Dispose** is sent by `task_cancel` after it has stopped the child and cancelled the task's queued runs (`mcp/OrchestratorMcpService.ts` 3474–3512; the order of the receipts in [`verifier/expected-mcp/tools/delegation.json`](../../verifier/expected-mcp/README.md)), and by the continuation worker for a disabled target.
- **Refused:** `… is not an app-owned task of thread …`.
- **Emits** `subagent.updated` with `completionDelivery {state: "acknowledged" | "disposed", observedByRunId}`. The handler also updates the run's cohort and cancels or rewrites a queued wake message when one exists; an acknowledgement with `observedByRunId: null` may emit nothing (it is in the no-event list). Note 02 section 2.9 has the branches.
- Observed (`codex/delegated_task.json`): acknowledge after delivery → `{state: "acknowledged", observedByRunId: <parent run>}`; dispose of a running task → `{state: "disposed", observedByRunId: null}`, and when that child later ended, no wake was sent to the parent.

### 2.12 `thread.create`

In the registry key already. New here: a thread created with `linkOrigin` (section 2.16), and the child threads that `delegated_task.request` creates itself, without a `thread.create` command.

### 2.13 `secret_request.record` (11974–12092)

- **Sender:** the `request_secret` MCP tool records the card (`status: "pending"` or `"cancelled"`; turn item id `turn-item:secret-request:<thread>:<key>`). `SecretRequests` records the answer with id `secret-request:<itemId>:<status>` (`saved` or `declined`).
- **Refused:** `Run X was not found.`, `Node N is not the root of run X.`, `Secret request … belongs to another run.`, `Turn item … is not a secret request.`
- **Emits** one `turn-item.updated`: a `secret_request` item, `waiting` then `completed`. No effect. The secret itself never enters the command.
- Observed: `claudeAgent/server_records.json`.
- Upstream tests: `SecretRequestRecord.test.ts`.

### 2.14 `thread.background-work.settle` (14866–15010)

- **Sender:** the effect worker after every successful `provider-turn.interrupt` effect that is not for a subagent, with id `<effectId>:background-work-settled`. If the provider did not respond it sends `thread.interrupt.unresponsive` instead.
- When nothing is left running the handler emits nothing; the command is in the no-event list and is accepted.
- That is the case in both scenarios that interrupt a turn, so the key shows no trace of it (section 4.2). Note 04 section 2.13 describes the handler.
- Upstream tests: `BackgroundWorkStop.integration.test.ts`.

### 2.15 `thread.stop` (15817–15940)

- **Client:** sent instead of `run.interrupt` when the server advertises the `threadStop` capability. Schema: contracts 3644–3653.
- **Decided** by picking the last run in `preparing`, `starting` or `running`, or else the latest run with pending background work, and handing it to `dispatchRunInterrupt` (15130–15611) with `holdQueue: true`. Unless `stopDelegatedTasks` is false or the thread has no app-owned children, it also queues the effect that stops them.
- **`task_cancel`** does not dispatch `thread.stop` directly. It calls `threadManagement.cancelDelegatedTask` (`Orchestrator.ts:18790`), which dispatches `thread.stop {stopDelegatedTasks: false, reason: "Stopped by an agent[: …]"}` and marks the task cancelled, then sends `queued-run.cancel` for queued runs (3394–3420).
- **Emits** at command time one `turn-item.updated` (the `…:signal:interrupt-request` item). **Effect:** `provider-turn.interrupt`. The run becomes `interrupted` when the provider confirms.
- Observed: `claudeAgent/thread_stop.json` matches what `run.interrupt` gives in the registry key's `turn_interrupt`. In `codex/delegated_task.json` a client-form `thread.stop` on child B sent `turn/interrupt`; the child run and the parent's task both end `interrupted`.
- Upstream tests: `ThreadStop.test.ts`.

### 2.16 `thread.link-origin.adopt` (11163–11199)

- **Sender:** thread handoff, id `command:handoff:<threadId>:adopt`.
- **Refused:** `Thread X is deleted.` A thread without `linkOrigin`, or already adopted, gives no event.
- **Emits** `thread.metadata-updated` with `linkOrigin.adopted: true`.
- `linkOrigin` is `{sessionId, label, access}` (contracts 123–134); `access` is `"full-access"`, not `"full"`.
- Observed: `claudeAgent/server_records.json`, on a thread whose id starts with `thread:import:`.

### 2.17 `provider.switch` (`dispatchThreadMutation`)

- **Client:** sent only when the chosen model's provider instance differs from the thread's; otherwise the client sends `thread.model-selection.set`.
- **Refused** unless `providerAdapters.get(<target instance>)` succeeds (5150–5160).
- Sets `providerInstanceId` and `modelSelection` (5993–6000); emits `thread.provider-switched` with the full thread (6088–6096).
- Observed (`claudeAgent/provider_switch.json`): `thread.provider-switched`, then `provider-session.detached` with reason `Provider or model selection changed.` for the old provider's session.
- Not observed: the next turn on the new provider and its `provider_handoff` context transfer (section 4.2).
- Upstream tests: `testkit/ProviderSwitch.integration.test.ts`, `ProviderSwitchService.test.ts`, `SelectionRestart.integration.test.ts`.

### 2.18 `thread.title.regeneration.complete`

See 2.4.

### 2.19 Steering a running turn

`message.dispatch` with `dispatchMode: "steer_active"` is in the registry key (`message_steering`). Observed again in `claudeAgent/steer_and_detach.json`: `message.updated` and `turn-item.updated` at command time, effect `provider-turn.steer`.

### 2.20 `project.create`, `project.meta.update` (`ProjectCommands.ts`, full)

- These are `ProjectCommand`s, not members of `OrchestrationV2Command`. `planProjectCommand` is a pure function from `{command, state: {project, workspaceOwner}, eventId, now}` to one event or a rejection. `project/ProjectService.ts:443` calls it under the project lock.
- Events have `aggregateKind: "project"`, `aggregateId` the project id, `correlationId` the command id, `causationEventId: null`.
- **`project.create`** → `project.created {projectId, title, workspaceRoot, defaultModelSelection, faviconPath: null, projectIcon: null, scripts, trackedFolders?, createdAt, updatedAt}`. `trackedFolders` is left out when empty.
- **`project.meta.update`** → `project.meta-updated` with only the fields the command set, plus `updatedAt`. `pinned` and `archived` become `pinnedAt` and `archivedAt`; repeating a pin or archive keeps the original time.
- **Rejections** (`ProjectCommandRejection`):
  - `ProjectCommandInvariantError`: the project already exists; a new script id is not valid as `script.<id>.run`; a monogram icon has more than two graphemes.
  - `ProjectCommandMissingProjectError`: update or delete of a project that does not exist or is deleted.
  - `ProjectWorkspaceConflictError`: another active project owns the workspace root.
- A script id that is already stored may stay invalid; only new ids are checked.
- `ProjectService` itself (how state is read, what else a create does) was not read.
- Upstream tests: `ProjectCommands.test.ts`.

## 3. Command ids of server-sent commands

| Command | Id |
|---|---|
| `thread.auto-settle` | `server:auto-settle:<threadId>:<uuid>` |
| `thread.settle` after a run | `server:settle-after-run:<runId>:<sequence>` |
| `provider-session.detach` (client) | `<commandId>:detach:<sessionId>` |
| `provider-session.detach` (delegate release) | `command:system:delegated-task-release:<resultRunId>:<sessionId>` |
| `prepared-run.*`, workspace metadata | `<creating command>:progress:worktree`, `:workspace`, `:progress:setup`, `:release`, `:fail` |
| `message.dispatch` (delegated result) | from the id allocator: fixture `delegated-completion`, name `dispatch` |
| `message.dispatch` (other continuations) | `provider-continuation:<messageId>` |
| `notification.delivery.accept` | `command:mailbox-accepted:<effectId>` |
| `thread.background-work.settle` | `<effectId>:background-work-settled` |
| `delegated_task.remote.request` | `command:mcp:<namespace>:remote-delegate:<key>` |
| `delegated_task.remote.complete` | `command:remote-task-complete:<taskId>:<uuid>` |
| `secret_request.record` (answer) | `secret-request:<turnItemId>:<status>` |
| `thread.title.regeneration.complete` | `<requestId>:title-complete` |
| `thread.link-origin.adopt` | `command:handoff:<threadId>:adopt` |
| `checkpoint.capture` (receipt) | `command:effect:checkpoint.capture:<runId>` |
| every command an MCP tool sends | `command:mcp:<provider session id>:<operation>:<key>`; the operations are listed in [note 23](23-mcp-server.md), section 2.3 |

## 4. What the daily key shows, and what it does not

### 4.1 Where each command is

| Scenario file | Commands scripted | Sent by upstream's workers during the run |
|---|---|---|
| `claudeAgent/thread_lifecycle.json` | `thread.visit` ×2, `thread.metadata.update`, `thread.auto-settle`, `thread.pin`, `thread.snooze`, `thread.settle` | `checkpoint.capture` |
| `claudeAgent/steer_and_detach.json` | `message.dispatch` (`steer_active`), `provider-session.detach` | `checkpoint.capture` |
| `claudeAgent/thread_stop.json` | `thread.stop`, `thread.visit` | `thread.background-work.settle` (no events) |
| `claudeAgent/server_records.json` | `secret_request.record` ×2, `delegated_task.remote.request`, `.remote.complete`, `thread.metadata.update` (regenerate), `thread.title.regeneration.complete`, `thread.create` (link origin), `thread.link-origin.adopt` | `checkpoint.capture` |
| `claudeAgent/provider_switch.json` | `provider.switch`, `thread.pin`, `thread.snooze` | `checkpoint.capture` |
| `claudeAgent/checkpoint_changed_files.json` | `thread.visit` | `checkpoint.capture` with changed files |
| `codex/delegated_task.json` | `delegated_task.request` ×2, `…completion-delivery.acknowledge`, `…dispose`, `thread.stop` (child) | result `message.dispatch`, `notification.delivery.accept`, `checkpoint.capture` ×3, `thread.background-work.settle` (no events) |
| `codex/delegated_task_worktree.json` | `delegated_task.request` ×2 (worktree), `prepared-run.progress` ×3, `thread.metadata.update` (workspace), `prepared-run.release`, `prepared-run.fail` | result `message.dispatch`, `notification.delivery.accept`, `checkpoint.capture` ×2 |

Commands written by hand in the scenarios, in place of a service the harness does not run, use the ids and fields read from that service's code. They were accepted by upstream's schema and orchestrator, but nothing checks that the real service sends exactly those fields. This applies to `thread.auto-settle`, the `prepared-run.*` chain and its metadata update, `secret_request.record`, `delegated_task.remote.*`, `thread.title.regeneration.complete`, `thread.link-origin.adopt`, and the `delegated_task.request` that stands for the MCP tool.

### 4.2 Not confirmed

- **`provider-session.detach` from the delegate release.** Read in code, never run: it needs a child on a provider with one process per thread, and the Claude replay fake cannot hold two sessions.
- **`thread.background-work.settle`.** That the effect worker sends it after an interrupt is read from `EffectWorker.ts`; the key cannot show it, because it emitted no event and the format has no receipts.
- **`task_cancel` as one unit**, including the task's cancelled marker set by `cancelDelegatedTask`: not in the daily key. It is recorded in the MCP key, where upstream's tool itself runs (`verifier/expected-mcp/tools/delegation.json`, steps 35 to 40; note 23, section 2.9).
- **A turn after `provider.switch`**, and so the `provider_handoff` context transfer (2 in the day's data).
- **Provider-native subagents** (19 in the day's data) are in the registry key's subagent recordings, not here.
- **`ProjectService`** around the project commands, and the project events' projection.
- **Why a stopped turn gets no checkpoint capture** while a stopped delegated child on Codex did.
- **Order of stored events** in the two Codex files was not compared across runs; only final state was.

## 5. Earlier notes

Nothing read here contradicts notes 01–06 or 14. Things they do not say, now recorded above:

- `thread.pin` on a settled thread sets `settledOverride: "active"`, and `thread.settle` clears `pinnedAt` and `snoozedUntil` (2.3). Note 02 lists the events but not this interplay.
- The first `message.dispatch` on a never-visited thread writes a read watermark one millisecond in the past (2.1). This is why most recordings start with a `thread.metadata-updated` and a thread that was visited first does not.
- `project.create` and `project.meta.update` are a separate command family (2.20). Note 14 names the MCP project tools only.
- The sender, id pattern and trigger of each server-sent command in one place (sections 1 and 3). Notes 01 and 06 give most of the ids. Not in them: the `delegate_task` tool's rule for `completionWake` (2.5), and the ids of `secret_request.record`, `delegated_task.remote.*`, `thread.title.regeneration.complete` and `thread.link-origin.adopt`.
- Upstream's Claude replay fake cannot replay two live sessions, which is why upstream's own delegation test and the daily key's delegation scenarios run on Codex. Note 15 describes the Codex fake's single cursor but not this limit of the Claude fake.
