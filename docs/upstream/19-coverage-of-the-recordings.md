> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 34/60 (56%) of cited lines unchanged, 31% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Coverage of the recordings
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), measured 2026-12-07 on Linux x64, Node 26.13.1
- Scope: which upstream lines each recording in `verifier/expected/` runs, set against the port plan in `docs/design/core.md` section 14; plus two assumptions of the design checked in code (sections 6 and 7)
- Data: [`verifier/coverage/`](../../verifier/coverage/README.md). Full tables: [19-coverage-tables.md](19-coverage-tables.md), generated from that data.

Paths without a directory are in `apps/server/src/orchestration-v2/`. Line numbers are upstream's at the pinned commit. "Code line" means a line that carries generated JavaScript; blank lines, comments and type-only lines are not code lines.

## Contents

1. How it was measured
2. The answer in numbers
3. Per file
4. Per milestone
5. The plan against the measurement
6. The test clock: what `TestClock.adjust` does
7. Stored events in the answer key
8. Corrections to the design and other notes
9. What was not measured
10. Exactly what was run and read

---

## 1. How it was measured

All nine `testkit/*ReplayFixtures.integration.test.ts` files were run in a private upstream worktree with a setup file (`verifier/coverage/tools/taliaCoverage.setup.ts`) that takes V8 precise block coverage through an inspector session on the test's own thread: counters are reset before each test and taken after it. This gives coverage per test in one run of each file, with no per-test restart. Module loading before a file's first test is recorded separately (`load.txt`).

V8 reports byte ranges of the code vitest actually runs (vite's transform of the TypeScript). `tools/convert.mjs` maps them back to TypeScript lines with the transform's source map. Vitest only sends a source map with a module while an inspector is open, so the setup file opens one on a random local port before the modules of interest load; five small files of `packages/shared` load before it and have no data.

A line counts as **run** when at least one source-map segment that maps to it starts inside a V8 block with a non-zero count. This is slightly wider than istanbul's line coverage: on `codex/simple`, every statement line that vitest's own `coverage-v8` provider reports as hit is run here too; 27 more lines in `Orchestrator.ts` count as run here, each a line where an arrow function is created (the call that receives it ran) but never called.

**Runs.** Codex was run three times and the other eight files twice; the data is the union per test. Upstream's races (see `verifier/volatile.json`) move a few branches between runs:

- The union over all 28 Codex tests was identical in all three runs, line for line. Everything in sections 2, 3 and 5 that speaks of "all Codex recordings" is therefore stable.
- Single tests differed by up to about 100 lines between runs. The largest: in one of three runs `turn_interrupt` ran a checkpoint capture after the Stop (`CheckpointCaptureService.ts` 76–, `CheckpointService.ts` 302–, `ProjectionStore.ts` 7618–) that the other two did not; a group of tests sometimes ran `Orchestrator.ts` 3701–3719 and `ProjectionStore.ts` 8013–8021, `EffectOutbox.ts` 345–346 and `ProjectionStore.ts` 1519, 1696–1756. Per-milestone counts (section 4) can move by that much.

**Every test passed in every run** (Codex 28, Claude 40, ACP registry 14, Cursor 11, Fx 11, Kiro 16, Muse 8, OpenCode 24, Pi 8).

**Scope of the tables.** The files under `orchestration-v2/` (not tests or testkits), `vcs/`, `persistence/` (migrations left out: every test runs all 133), `packages/provider-core/src/server/` and `packages/effect-codex-app-server/src/`. The data in `verifier/coverage/` covers all of `apps/server/src` and `packages/*/src`.

**What "run" does and does not say.** A line no recording runs cannot be checked against the answer key; it may still be needed in production (for example the file-restore safety checks, section 5.1). A line a recording runs is needed to reproduce that recording, unless it only logs, traces or counts.

## 2. The answer in numbers

In the scope above (142,726 code lines, of which 41,223 are the generated Codex protocol schema):

| | Code lines run |
|---|---:|
| `codex/simple` | 15,321 |
| all 28 Codex tests | 22,068 |
| every test of all nine drivers | 33,163 |

Against the design's section 14 (M0 to M8, every range and named function resolved to lines; see the tables, part 3):

| | Code lines |
|---|---:|
| Planned | 33,530 |
| Planned and run by a Codex recording | 14,637 (44%) |
| Planned, run only while modules load | 1,739 |
| Planned and never run by a Codex recording | 17,154 (51%) |
| Run by a Codex recording and not planned | 7,509 |
| of which in files the plan does not name at all | 2,684 |

So the plan is about 2.3 times what the Codex recordings need, and it misses about a third (7,509 of 22,146) of what they do run. The milestone M1 alone plans 20,223 code lines; `codex/simple` runs 6,496 of them and no Codex recording runs 9,979.

## 3. Per file

For the files named in the task. "any" adds the other eight drivers. "load only" ran at module load and in no Codex test. Code = Codex + load only + never.

| File | Code | simple | all Codex | any | load only | never (Codex) |
|---|---:|---:|---:|---:|---:|---:|
| Orchestrator.ts | 17,373 | 2,247 | 3,937 | 5,034 | 227 | 13,209 |
| ProjectionStore.ts | 7,205 | 2,132 | 2,579 | 2,995 | 318 | 4,308 |
| EventSink.ts | 1,024 | 507 | 519 | 616 | 65 | 440 |
| EffectOutbox.ts | 552 | 196 | 196 | 223 | 181 | 175 |
| EffectWorker.ts | 1,056 | 196 | 302 | 380 | 76 | 678 |
| ProviderTurnStartService.ts | 2,774 | 719 | 892 | 1,216 | 113 | 1,769 |
| RunExecutionService.ts | 2,093 | 761 | 1,086 | 1,155 | 83 | 924 |
| ProviderSessionManager.ts | 3,605 | 1,287 | 1,484 | 1,705 | 147 | 1,974 |
| ProviderEventIngestor.ts | 816 | 245 | 431 | 490 | 57 | 328 |
| CheckpointService.ts | 994 | 334 | 355 | 355 | 87 | 552 |
| CheckpointCaptureService.ts | 392 | 201 | 205 | 218 | 30 | 157 |
| CheckpointRollbackService.ts | 546 | 21 | 245 | 245 | 52 | 249 |
| CheckpointRestoreSafety.ts | 190 | 0 | 0 | 0 | 9 | 181 |
| Adapters/CodexAdapterV2.ts | 9,129 | 1,976 | 4,597 | 4,597 | 325 | 4,207 |
| ProviderCommitBatch.ts | 428 | 335 | 336 | 345 | 31 | 61 |
| persistence/OrchestrationEventStore.ts | 482 | 214 | 230 | 230 | 68 | 184 |
| vcs/GitVcsDriver.ts | 2,202 | 661 | 686 | 686 | 67 | 1,449 |
| vcs/GitVcsDriverCore.ts | 9,035 | 524 | 524 | 524 | 241 | 8,270 |
| vcs/VcsProcess.ts | 337 | 147 | 147 | 147 | 72 | 118 |
| provider-core IdAllocator.ts | 298 | 103 | 154 | 179 | 68 | 76 |
| provider-core ProviderAdapter.ts | 464 | 0 | 0 | 3 | 394 | 70 |
| provider-core failure.ts | 355 | 109 | 109 | 193 | 55 | 191 |
| provider-core subagentProjection.ts | 500 | 0 | 168 | 175 | 19 | 313 |
| effect-codex-app-server protocol.ts | 471 | 278 | 318 | 318 | 29 | 124 |
| effect-codex-app-server client.ts | 194 | 106 | 123 | 123 | 30 | 41 |
| effect-codex-app-server _internal/stdio.ts | 124 | 0 | 0 | 0 | 25 | 99 |
| effect-codex-app-server replay.ts | 512 | 289 | 305 | 305 | 103 | 104 |

Every other file of the scope is in the tables, part 1, and the line ranges (run by `simple`, run by the other Codex recordings, never run) for these files are in the tables, "Ranges for the named files".

Things the table shows on its own:

- `ProviderAdapter.ts` runs only at load: it is types, schemas and tags. `_internal/stdio.ts` never runs: the replay harness talks to the adapter through `replay.ts` (the scripted peer, in the same package), not a child process. The stdio transport is needed in production but no recording checks it.
- `CheckpointRestoreSafety.ts` never runs, and neither do `CheckpointService.restore` (882–981) or `GitVcsDriver`'s `restoreCheckpoint` (2408–2639): every `checkpoint.rollback` in the answer key, in all drivers, has `restoreFiles: false`. The answer key checks rewinding the conversation, never restoring files.
- `ProviderCommitBatch.ts` (design S2 leaves batching out) runs almost entirely in every recording. That is expected: upstream batches every provider event. S2 stands; the lines are listed in 5.2 so that it is a decision, not an oversight.
- The other drivers add about 1,100 lines of `Orchestrator.ts` and 400 of `ProjectionStore.ts` beyond Codex.

Files in the scope that no test loads at all (so they have no data): 41, the largest `PullRequestSyncReactor.ts`, `ThreadSettlementService.ts`, `PullRequestWatchReactor.ts`, `ThreadSearch.ts`, `ThreadPullRequestService.ts`, `ThreadStream.ts`, `runtimeLayer.ts` (the production wiring; the harness builds its own), `http.ts`, `ThreadMessageIntake.ts`, `persistence/ProviderSessionRuntime.ts` and the auth tables. `ThreadLaunchService.ts` is loaded but never runs.

## 4. Per milestone

M1 is everything `codex/simple` runs. Each later milestone counts the lines its recordings run that no earlier milestone's recordings ran (milestone membership as in design section 14, including the three Codex extra tests: `persists_recorded_…` in M2 and both `prompt_delivery_after_Stop` in M3).

| File | M1 | M2 | M3 | M4 | M5 | M6 | M7 | M8 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Orchestrator.ts | 2,247 | 51 | 324 | 639 | 325 | 157 | 125 | 69 |
| ProjectionStore.ts | 2,132 | 47 | 44 | 30 | 31 | 60 | 133 | 102 |
| EventSink.ts | 507 | 1 | | 6 | | 5 | | |
| EffectOutbox.ts | 196 | | | | | | | |
| EffectWorker.ts | 196 | | 36 | | 30 | 23 | 17 | |
| ProviderTurnStartService.ts | 719 | 123 | 23 | | | | 25 | 2 |
| RunExecutionService.ts | 761 | 30 | 45 | | 2 | 8 | | 240 |
| ProviderSessionManager.ts | 1,287 | 109 | 22 | 20 | 3 | 9 | 22 | 12 |
| ProviderEventIngestor.ts | 245 | 79 | | | 31 | 9 | | 67 |
| CheckpointService.ts | 334 | 2 | | | | | 19 | |
| CheckpointCaptureService.ts | 201 | 2 | | | | | 2 | |
| CheckpointRollbackService.ts | 21 | | | | | | 224 | |
| Adapters/CodexAdapterV2.ts | 1,976 | 546 | 490 | | 70 | 526 | 286 | 703 |
| ProviderTurnControlService.ts | 22 | | 71 | | 54 | | | |
| CommandOutputHub.ts | 12 | 36 | | | | | | |

The full table, every file, and the added line ranges per milestone and file are in the tables, part 2.

What stands out:

- **M1 is nearly all of it.** `simple` runs 2,247 of the 3,937 `Orchestrator.ts` lines that any Codex recording runs, and 1,976 of 4,597 in the Codex adapter. After M1, the orchestrator grows most in M4 (queue, 639) and M5 (steering, 325) and M3 (interrupt, 324); the adapter in M8 (subagents, 703), M2 (content, 546) and M6 (requests, 526).
- **M4 adds nothing to `EffectOutbox`, `EventSink` or checkpoints**; it is orchestrator queue logic plus `QueuedRunOrder.ts` (25).
- **M7 is mostly `CheckpointRollbackService.ts` (224)** and adapter rollback (286), with no file restore (section 3).
- **M8 is the adapter (703) and `RunExecutionService.ts` child routing (240).**

## 5. The plan against the measurement

The tables, part 3, has the full lists with line ranges and the enclosing function of each block. This section names the blocks that change the plan. Blocks are given as `first–last (code lines, function)`.

### 5.1 Planned, never run by any Codex recording (cut, stub, or port unchecked)

Per planned milestone, the planned code lines and where they first run:

| Planned in | Code lines | First run in M1–M8 | Load only | Never |
|---|---:|---:|---:|---:|
| M0 | 3,773 | 1,950 | 207 | 1,616 |
| M1 | 20,223 | 8,942 | 1,302 | 9,979 |
| M2 | 390 | 144 | 36 | 210 |
| M3 | 1,729 | 641 | 38 | 1,050 |
| M4 | 1,734 | 806 | | 928 |
| M5 | 1,316 | 391 | | 925 |
| M6 | 698 | 232 | 32 | 434 |
| M7 | 2,273 | 564 | 105 | 1,604 |
| M8 | 1,394 | 967 | 19 | 408 |

(M5's planned range of the adapter, 8893–10345, overlaps M1's 8893–9356; overlapping lines count in the earlier milestone. A planned line first run by a later milestone's recordings counts in "first run".)

The largest never-run blocks inside planned ranges, by file:

- **`Orchestrator.ts`** (6,912 planned, 4,263 never):
  - `dispatchSteerIntoRun`: 7329–7498 (170) and 7553–7731 (176), plus 7282–7322 and 7734–7760. Of M5's 1,316 planned lines, 391 run (264 of them first in `message_steering`); the provider-switch and restart branches of the steer are never taken.
  - `failQueuedRunStart` 2499–2621 (120, planned M4); `requeueUnreadSteers` body 3820–3943 (120, planned M1 and M4: entered on every dispatch, nothing to requeue in any recording); large parts of `startNextQueuedRunOnce`: 3155–3220 (66, handoff), 3379–3457 (handoff turn items, execution identity), 3485–3527.
  - Message dispatch, phase A to C: 7833–8143 in pieces (7901–7942 recovery, 7945–8004, 8035–8057, 8117–8143) and phase C 8196–8549 in pieces (8265–8289, 8308–8345, 8373–8400, 8421–8451, 8527–8549). The design ports phase C "as written"; most of it is never taken.
  - Runtime requests (M6): 12634–12709 (75), 12723–12783 (60), 12856–12903 (46) in `dispatchRuntimeRequestRespond`; `dispatchRuntimeRequestDeliveryFail` 12946–12994 and 12998–13035: never.
  - Interrupt (M3): `dispatchRunInterrupt` 15328–15493 (160), 15525–15566; `dispatchInterruptUnresponsive` 14817–14863, 14890–14945; `endNativeSubagentTrees` 14129–14195. Of M3's 1,729 planned lines, 641 run (549 of them first in the M3 recordings).
  - Rollback (M7): 16011–16033, 16038–16059, 16101–16127, 16203–16236 of the planned 15941–16242.
  - Router (M1, 17234–17793): the `case` arms for commands no recording sends, 17278–17491 (205), 17572–17704 (131), 17726–17783 (58); receipt replay 17796–17840 (44, never taken) and 17932–17986.
- **`ProviderTurnStartService.ts`** (2,394 planned, 1,609 never): `settleRunBeforeStart` 576–671 (74); in `start`: 949–1046 (96, compaction and native threads), 1071–1116 (worktree set-up), 1176–1225, 1296–1337, 1361–1425; recovery hand-off 1725–1768, 1788–1872, 1881–2085 (201); `startWithHandoffs` 2624–2756 (126); `recoverLostNativeSession` 2774–2869 (94). The M1 row "steps 1, 2, 9, 11, 12, 16b, 18, 19 of `start` (674–2947)" should be the run ranges in the tables, not 674–2947.
- **`Adapters/CodexAdapterV2.ts`** (9,009 planned, 4,199 never): failure classification and retry items 1351–1597 (143: `parseCodexRetryProgress` to `isPersistentCodexDynamicTool`; it sits inside the range 1100–1713 that M7 plans as "rollback math", but it is not rollback; the rollback count is `resolveCodexRollbackTurnCount` at 1346); `makeCodexProtocolThreadRouter` 1954–2098 (133); spawner 2109–2168; goal commands 8258–8343, 8602–8659, 8668–8755; retry capacity 8073–8199 (122); MCP app items 5042–5127; image generation 4964–5010; dynamic tools 4909–4960, 3516–3558; compaction 6033–6098; the approval handlers for MCP elicitation and permissions 6847–7155 (in `openSession`); `forkThread` 10242–10342 (101) and parts of `rollbackThread` 10100–10157.
- **`ProjectionStore.ts`** (2,760 planned, 1,311 never): `threadShellFromProjection` 2037–2247 (205; the shell the answer key compares is the SQL shell, design section 18, so this in-memory derivation is never used); the in-memory fold's cases for commands no recording sends, 1236–1390 (155); `buildVisibleTurnItems` 1942–1989 (fork reads); windowed reads 5600–5738 (90) and 5853–5953; settlement and pull-request reads 10972–11150, 11190–11248.
- **`EffectWorker.ts`** (803 planned, 538 never): executor arms never used: `provider-runtime.continue` 166–275 (110), the later branches of the `provider-turn.steer` arm 400–480 (78; the arm itself runs, 367–399), `provider-turn.restart` 491–534, `scheduled-tasks.cleanup` and the arms after it 650–764 (112).
- **`ProviderSessionManager.ts`** (1,258 planned, 602 never): `releaseIfStillIdle` 1868–1960 (83, planned M7: the release in `thread_rollback_after_restart` goes through `unloadIdleThread`, 2515–2540 and 2658–2687, instead); `unloadUnattachedProviderThreads` 2457–2512; 2542–2657 (110, pending-work retries).
- **`vcs/GitVcsDriver.ts`** (1,122 planned, 726 never): `restoreCheckpoint` 2408–2639 (210) and `diffCheckpoints` 2643–2717 (69): never. Inside `capture.once` (1368–2227): 1714–1766, 1802–1856, 1960–2034.
- **`CheckpointService.ts`**: `restore` 882–981 (96). **`CheckpointRestoreSafety.ts`**: all of it. **`CommandOutputHub.ts`**: `subscribe` 161–305 (136; nothing subscribes in replay). **`RuntimePolicy.ts`** 141–201 (59). **`RunFinalizationService.ts`** 116–201 (79). **`subagentProjection.ts`**: 271–396 (107, delegated-task reports), 482–556, 561–648.
- **`EventSink.ts`**: `writeIfProviderThreadOwnerEffect` 648–702 (43).

Two cautions. `CheckpointRestoreSafety`, file restore and the stdio transport are needed for daily use; cutting them from a milestone means porting them later or porting them with their own tests (design W2 already checks git against upstream directly). And the never-run lines of a planned function are often its error branches: they belong to the function, and the port should keep their shape even where the answer key cannot check them.

### 5.2 Run by a Codex recording, not planned (extend)

7,509 code lines. Grouped by what they are; the tables, part 3, list every block.

**Pipeline infrastructure the plan's ranges stop short of (M1):**

- `EffectOutbox.ts`: `rowToEffect` 314–330, the layer 334–354, `enqueue`/`get` 437–491, cancellation 585–611, `nextClaimableAt` 701–752, `pruneSettled` 854–860. The plan's three ranges (36–147, 356–422, 648–700) miss about half of what runs.
- `EventSink.ts`: the layer set-up 293–323, `projectedThreadIds` 86–91, and the commit path through the provider batch coordinator 1118–1261 (`commitThenPublish`, `withProviderBatch`, `consumeProviderEvents`). With S2 most of this becomes the unbatched path; `commitThenPublish` (1118–1137) stays.
- `ProviderCommitBatch.ts` (336, unplanned, see S2), `RunMetrics.ts` `makeRunOutcomeRecorder` 45–106 (55, `EventSink`'s run outcomes), `ShellChangeLog.ts` 41–100 (49), `ThreadViewers.ts`, `ShellStream.ts` 591–638.
- `persistence/OrchestrationCommandReceipts.ts` 53–164 (57): the SQL repository under `CommandReceiptStore.ts`.
- `Orchestrator.ts`: `commandThreadId` 703–771 (69, which thread a command locks), `nextRunOrdinal` 637–662, the start of `makeOrchestrator` and the background fibers it forks 18503–18605 and 18743–19032, `streamDomainEvents` 19111–19117.

**Reads the plan does not name (`ProjectionStore.ts`, 1,136 lines):**

- Message ordering and row decoding: `parseEncodedPayload` and field decoders 1674–1693, `decodeRows` and `sortMessagesByTurnItemOrder` 1705–1745 (the function is at 1718; the design's 5746–5796 is its call site), local visible turn items 1748–1772. These are M0.
- Command context reads: `getTurnStartContext` 6542–6658, `getTurnStartHistory` 6662–6669, `getProviderSwitchHistory` 6680–6764, `getInheritedBackgroundTurnItems` 6767–6806, `getPlan` 7248–7258, `getProviderControlContext` 7329–7377 (M3), `getRuntimeRequest` and `getRuntimeResponseContext` 7313–7321, 7459–7505 (M6), `getCheckpointRefresh` 7554–7634, `getCheckpointCaptureContext` 7643–7684, `getCheckpointRollbackContext` 7712–7881 (M7), `getDelegatedChildControls` 7902–7986 (M8), `getTurnItem` 8142–8147.
- Command-read helpers 4374–4630 (`retainedWindowRows`, `recentCommandRunIds`, `readCommandPrompts`, `completedCommandRunFloor`), and 12205–12289.

**Sessions and run execution:**

- `ProviderSessionManager.ts` (828): subscriber publishing 900–1015, released-thread writes 1088–1263, 1331–1435, `ensureThreadAttached` and `markProviderThreadLoaded` 2124–2183, 2255–2346, `persistProviderSessionUpdate` 3177–3219, retry stall watch 3278–3369, shutdown 3613–3675, and the layer set-up 482–758.
- `RunExecutionService.ts` (253): `startRootRun`'s provider event fiber and `startTurn` 2280–2392, `routeEvent` 1725–1808, `writeFinalRunEvents` tail and `captureRunBaseline` 1091–1127.
- `ProviderTurnStartService.ts`: `abandonedProviderTurns` 128–178, `unsettledStoppedProviderTurn` 208–243, layer 423–439.
- `ProviderEventIngestor.ts`: `ingestNormalized` 772–938 (the plan stops at 760), `syncSubagentThreadModel` 350–371 (M8).

**Checkpoints and git:** the named `CheckpointService` functions are thin; the work is in `scopeRef` and `checkpointIdForScopeOrdinal` 288–370, `captureWorkspaceCheckpoint` and `probeRepository` 383–502, `captureScopeBaselineLocked` 493–567, `captureSummarized` 662–863, `deleteStaleRefs` 1226–1234. Plan `CheckpointService.ts` 288–870 and 1164–1268 instead of four names. In git: `GitVcsDriver.ts` `gitCommand` 712–742, `makeVcsDriverShape` 760–816, `resolveCheckpointCommit`, `resolveCaptureRepository`, `durableWrite`, `readHeadMoves`, `captureIndexes` 1075–1353 (before the planned 1368), `deleteCheckpointRefs` 2975–3031 (M7); and whole files the plan does not name: `vcs/checkpointCaptureIndex.ts` (181), `vcs/VcsDriverRegistry.ts` (120), `vcs/VcsProjectConfig.ts` (46), and 524 lines of `vcs/GitVcsDriverCore.ts` (construction and caches, 1241–1291 and many small blocks).

**Adapter and provider framework:** `Adapters/ProviderTextDeltaCoalescer.ts` (88, assistant text coalescing, run by `simple`); `CodexAdapterV2.ts` 2265–2296 (MCP session state in `makeCodexAdapterV2`) and 10356–10360; `provider-core` `McpProviderSessions.ts` (84), `collectStreamText.ts` (45), `handoffBudget.ts` (47, M2), `instanceEnvironment.ts` (33), `runtimeInstructions.ts`, `notification.ts`, `attachmentPrompt.ts`; `effect-codex-app-server` `_internal/shared.ts` (41). `effect-codex-app-server/src/replay.ts` (305) is the scripted peer: it is `talia-replay`'s spec, not core.

**Small policy and helper files:** `CommandPolicy.ts` 74–204 beyond the planned 206–300 (`isNativeMaintenanceCommand`, `resolveMessageDispatch`, `isActiveRun`, `providerTurnCapabilities`), `QueuedRunOrder.ts` (M4), `runInterruptResult.ts` (M3), `modelSwitch.ts`, `contextBoundary.ts`, `ContextHandoffService.ts`, `ContextHandoffDelivery.ts` (M2), `RestartBackgroundNote.ts`, `ProjectStore.ts`, `ProviderAdapterRegistry.ts`, `ThreadFind.ts`, `messageSearchIndex.ts` (the search triggers the schema needs), `ProjectionMaintenance.ts`.

**Persistence set-up:** `Migrations.ts`, `Sqlite.ts`, `reconcileV2PreviewMigration.ts`. talia creates the head schema directly (design section 15.5), so these are not to port, but `messageSearchIndex.ts` defines triggers that are part of that schema.

### 5.3 Needed earlier than planned

Lines a milestone's recordings run that the plan puts in a later milestone (blocks of 5 or more; full list in the tables, part 3):

- **M1 needs M4's queue start.** Every `start_immediately` dispatch calls `requeueUnreadSteers` and `startNextQueuedRun` (`Orchestrator.ts:17889–17901`), and every run end does through the run reactor (`handleRunUpdate`, 18415). `simple` runs 314 lines the plan puts in M4: `startNextQueuedRunOnce` 2703–2715, 2868–2873, 2981–2987, 3034–3038, 3282–3377, 3574–3637; `awaitsCheckpointCapture` 3749–3759; the run reactor 18308–18501 (`syncDelegatedParentTask`, `updateDelegatedParentTask`, `handleRunUpdate`, `reactAfterFailedCapture`). The design's "queue stubs, read only, 60 lines" for M1 is not enough: the run reactor and the main path of `startNextQueuedRunOnce` are M1.
- **M1 needs pieces planned for M7 and M8 in the adapter and sessions:** `CodexAdapterV2.ts` `getNativeThreadId`/`providerThreadFromCodexThread` 1108–1158 and `isDescendantCodexTurn` 1646–1650 (planned M7), `rememberSubagentTurnStarted`/`updateSubagentSelection` 3863–3897 (M8); `ProviderSessionManager.ts` `holdThreadLoaded` 2353–2416 (M7); `RunExecutionService.ts` `trackChildLifecycle` and `threadHasPendingBackgroundWork` 1509–1700 in pieces (M8); `EventSink.ts` `guardUserInputCancellations` 367–409 (M6); `ProviderEventIngestor.ts` 251–310 (M2 and M6); `CheckpointRollbackService.ts` layer 135–150 (M7). Most are the "nothing to do" path of a later feature, run on every turn.
- **M2 needs** `CodexAdapterV2.ts` 4304–4318 (M8) and `RunExecutionService.ts` 1604–1625 (M8). **M6 needs** `CodexAdapterV2.ts` `approvalOwnerCodexTurn` 1631–1638 (M7).

The off-diagonal counts (who first runs what the plan put where) are in the tables, part 3, "Milestone placement".

## 6. The test clock: what `TestClock.adjust` does

Read: `effect@4.2.0` `src/testing/TestClock.ts` (all 774 lines; upstream's pnpm patch for `effect@4.2.0` touches only `ai/` MCP files, and `dist/testing/TestClock.js` has the same `runBody`), `src/internal/effect.ts` 1270–1310 (callback resume), 638–700 and 804–816 (fiber `evaluate`, `yieldNow`), 6041–6076 (latch); upstream `testkit/DeterministicRuntime.ts` (all), `testkit/ProviderReplayFixtures.ts` 125–160, `testkit/OrchestratorScenario.ts` 236–320, 600–700, 775–807.

### 6.1 Which clock the recordings run under

`runFixtureProvider` wraps the scenario in `provideDeterministicTestRuntime` (`ProviderReplayFixtures.ts:155`), which provides `TestClock.layer()` and `Random.withSeed(0x1234_5678)` (`DeterministicRuntime.ts`). `TestClock.layer()` provides two services, not one: `Clock` (the test clock) and `Scheduler` (a `TrackingScheduler` wrapped around the current one, `TestClock.ts:510–587`). `it.effect` also provides a `TestClock` (`@effect/vitest` `internal.ts:68, 513`); the inner one wins for everything the scenario runs.

The harness advances the clock in three places, all with `TestClock.adjust`: an `advance_clock` step (`OrchestratorScenario.ts:673`), the same step with `awaitProviderSessionRelease` (679, then it waits up to 60 s of real time for a `provider-session.updated` event with status `stopped` on that thread), and `finish_held_run` (624, by the replay gate's recorded debounce). The harness's own timeouts run on the live clock (`Clock.Clock.defaultValue()`).

### 6.2 `sleep`

`sleep(d)` (`TestClock.ts:345–373`):

1. `end = now + toMillis(d)`. If `end <= now` it returns at once: a sleep of zero or less never suspends and is never registered.
2. Otherwise it inserts `{ timestamp: end, latch }` into `sleeps`, which is kept sorted by descending timestamp. The binary search places the new entry *before* existing entries with the same timestamp; `adjust` pops from the end, so entries with equal deadlines wake in registration order.
3. It starts the "test is using time but not advancing the clock" warning timer (live clock, 1 s; only once per clock) and waits on the latch. If the sleeping fiber is interrupted, its entry is removed.

### 6.3 `adjust(d)`

`adjust` (`TestClock.ts:375–380`) runs `warningDone` (cancels the warning timer), then `run`, which holds a one-permit semaphore so that adjusts and `setTime`s never overlap, and runs `runBody` (485–508):

1. **Barrier.** It forks a child fiber that only yields, and awaits it (`Fiber.await(forkChild(yieldNow))`). That is two scheduler rounds, not one: one for the forked fiber to start and one for its `yieldNow`. Work that was already scheduled runs for two rounds before the clock moves; work that needs a third round reads the new clock. When the child ends, the adjusting fiber is resumed in the same call and goes on at once, ahead of whatever the second round scheduled. Measured by running Effect (see below): a fiber forked just before `adjust` logs its first two segments (separated by one `yieldNow`) at the old clock value and its third at the new one; with one `yieldNow` between the fork and the `adjust` it is three segments, with two it is four.
2. **Target.** `endTimestamp = now + millis`, computed after the barrier.
3. **Loop.** While the earliest sleep's deadline is `<= endTimestamp`: pop it (earliest deadline; ties in registration order), set the clock to its deadline (`advanceTo`: `currentTimestamp = deadline`, wall nanoseconds = deadline, monotonic nanoseconds += the step), then `wake` its latch.
4. **End.** Set the clock to `endTimestamp`. Wall and monotonic nanoseconds are then set exactly to their values before the adjust plus `d` in nanoseconds (so sub-millisecond parts are not lost).

`wake(latch)` (438–458) is where the design's "yields once" is wrong:

- It opens the latch inside `runTracked`, which marks a tracker as current. Opening the latch resumes the sleeping fiber synchronously, in that call (`Latch.openUnsafe` → `flushWaiters` → the callback's `resume` → `fiber.evaluate`), so the woken fiber runs until it next suspends.
- Every task scheduled on the `TrackingScheduler` while a tracker is current is counted (`pending++`), and runs with the same tracker current; this covers fibers it forks, `yieldNow`s and automatic yields, and other fibers it resumes (a `Deferred`, a `Queue`, a semaphore). When the count is zero again, the wake is over.
- So `adjust` waits until the woken fiber, and everything it set going through the scheduler, has run as far as it can without the outside world. Work that continues from an I/O callback (a promise, a child process such as `git`, a socket, a timer of the live clock) runs with no tracker and is **not** waited for.
- If the count does not reach zero within `warningDelay` (1 s of real time), it logs "A fiber woken by the test clock is still running without suspending…" and goes on.
- Then one `yieldNow`. With nothing scheduled by the wake, it is only that `yieldNow`.

**A sleeper that sleeps again inside the same adjust.** The loop re-reads `sleeps` on every iteration. A fiber woken at deadline `t1` that calls `sleep(d2)` before it suspends (during the tracked run) registers `end = t1 + d2`, because the clock reads `t1` at that moment. If `t1 + d2 <= endTimestamp` the loop wakes it in the same adjust, with the clock at `t1 + d2`; if `t1 + d2` equals the deadline of a sleep registered earlier, it wakes after that one. A sleep registered after the woken work has left the tracked run (after I/O) is measured from whatever the clock reads by then: a later deadline inside the same adjust, `endTimestamp`, or a later adjust's value.

**What a woken fiber reads.** Every clock read during a wake returns that sleeper's deadline, not the adjust's target. That is why timer writes in the answer key carry values like `120002`.

### 6.4 What changes in the design

Section 9.1 of `docs/design/core.md` describes `advance(d)` as "wakes it and yields once to the runtime". Upstream does more, and the difference can move a timestamp:

| Upstream (`TestClock.adjust`) | Design section 9.1 before this note |
|---|---|
| A barrier of two scheduler rounds before the target is computed | Not mentioned |
| After each wake, waits until all scheduler work the wake set going has run (I/O excluded), 1 s real-time cap, then one yield | One yield |
| Sleeps registered during a wake with deadline `<= target` wake in the same advance, at their own deadline | Implied by "repeatedly takes the earliest", not stated |
| `sleep(0)` and negative sleeps never register | Not mentioned |
| Wall and monotonic time end at exactly start + `d` (nanoseconds) | Millisecond `now` only |

In tokio terms the wake step is "run the current-thread runtime until no task is ready, then yield once", not `yield_now()` once. A woken task that is several awaits deep (a store round trip through `spawn_blocking`, a channel hop to the writer thread) would observe the target instant under "yield once" where upstream would have stamped the deadline, if that work only goes through scheduler hops. Conversely, work that waits on a child process (git) is not waited for upstream either.

### 6.5 Checked by running it

Added with `crates/talia-provider`. `crates/talia-provider/tests/upstream/clock.mjs` runs 26 scenarios under `TestClock.layer()` with upstream's own `effect@4.2.0` and records what each logs (label, clock value); `clock.expected.json` is its output, and `ManualClock` is held against it. What the runs settled beyond the reading above:

- The barrier is two scheduler rounds (6.3, step 1).
- A fiber's synchronous work between two suspensions is one piece: a store call made with the synchronous SQLite client cannot be seen half done by `adjust`. On tokio the call leaves the thread, so `ManualClock` needs a mark for it (`docs/design/core.md`, section 9.1). The sentence above, "work that waits on a child process (git) is not waited for upstream either", stays true for child processes and sockets; it must not be read as covering store calls.
- Work that was already in flight when a sleeper wakes, and that the wake did not set going, is not waited for: it goes on at its own pace, reads the sleeper's deadline while that wake is being settled, and may finish after the adjust. `ManualClock` waits for it; this is its one recorded difference.
- A woken sleeper is resumed inside the `adjust` call, before tasks already in the scheduler's queue.

## 7. Stored events in the answer key

Question (design 16.2, item 4): were `result.storedEvents` rewritten, for example by `projectStoredEventForWire`, before the dump?

**No. They are the events as committed, encoded with the stored-event schema; they were neither projected for the wire nor read back from SQLite in their stored form.** The chain:

1. `TaliaDump.ts` writes `input.result.storedEvents.map(encodeStored)`, where `encodeStored` is `Schema.encodeUnknownSync(Schema.toCodecJson(OrchestrationV2StoredEvent))`. It imports nothing from `wireProjection`. The patch beside it only passes `result` through.
2. `result.storedEvents` comes from `runOrchestratorV2ProviderReplayScenario` (`OrchestratorScenario.ts:791–796`): the events observed on `orchestrator.streamStoredEvents`, sorted by sequence (the dispatch results are used only if nothing was observed, which never happened: every file has sequences 1…N without a gap).
3. `streamStoredEvents` is `eventSink.stream()` with no input (`Orchestrator.ts:19093`). `projectStoredEventForWire` is applied only when `bounded: true` (`EventSink.ts:1078–1081`, 1097–1105), which is `streamStoredEventsFrom` (19101), the client-facing stream. The unbounded stream is `concat(replay(highWater), live)` (1106–1114).
4. The live part is what `publishStoredEvents` publishes after commit (`EventSink.ts:325–363`, called at 560, 639, 700, 729, 909). What is published is the return value of `eventStore.append`, which is `appendAgentEvents` (`persistence/OrchestrationEventStore.ts:465–560`): for each event it inserts the encoded row, then returns `decodeV2StoredEvent({ sequence, commandId, event })` built from the **in-memory event**, not from the inserted row. So the prompt dedupe that the insert may apply (`prompt: ''` and `promptSequence` in the row) is never seen in the published event.
5. The replay part, if the subscriber's subscription happened after the first commit, reads rows through `readApplicationRows`, whose `restoredPayloadJson` (316–327) puts the deduplicated prompt back. Either way the event matches the committed one.

6. The events `apply` folds are the same objects. Every write path in `EventSink` (`writeEffect` 504–705, the commit path 809–990) runs `normalizeEvents`, then `eventStore.append`, then `applyStoredEvents` on the returned stored events (466–480: `projectionStore.apply(stored.event)` for each, in order), and publishes those same stored events after commit (`commitThenPublish`, 1118–1137; with a provider batch the publish is deferred to the batch's end, same objects).

Consequences for M0: the stored events in `verifier/expected/` are exactly what upstream's SQL `apply` received, after `normalizeEvents`, with full prompts. Folding them in sequence order reproduces upstream's fold input. Design 16.2 item 4 is confirmed.

## 8. Corrections to the design and other notes

Made in `docs/design/core.md` in the same change:

1. **Section 9.1, `ManualClock`.** `advance` now matches section 6 here: barrier first, then per due sleeper set the clock to its deadline and run until the work it woke has settled (scheduler hops only, not I/O), then yield once; sleeps of zero do not register; sleeps registered during a wake that fall due before the target wake in the same advance.
2. **Section 16.1.** The "Clock" row and the `projectStoredEventForWire` question under "M0 apply" are answered here.
3. **Section 16.2.** Item 1 (clock): order and per-deadline stamping confirmed; "yields once" refuted. Item 4 (stored events): confirmed. Item 10 (unreachable branches): measured, this note.
4. **Section 16.1, M0 reads:** `sortMessagesByTurnItemOrder` is at `ProjectionStore.ts:1718`; 5746–5796 is the code around its call (5785).
5. **Section 14** gets a pointer to this note; its ranges are left as written so the comparison in section 5 stays readable. Rewriting the plan from section 5 is the coordinating thread's call.

Not changed, for whoever owns them:

- Design section 14, M1 "Queue stubs … read only": the run reactor (18308–18501) and the main path of `startNextQueuedRunOnce` run in `codex/simple` (section 5.3).
- Design section 14, M7 "file restore", `CheckpointService.restore`, `GitVcsDriver` restore and `CheckpointRestoreSafety.ts`: no recording restores files (section 3).
- Design section 14, M7, `CodexAdapterV2.ts` 1100–1713 "rollback math": most of that range is failure classification and retry items (section 5.1).
- The overview's statement that only `thread.create` … `thread.fork` appear is unchanged and agrees with the coverage of the router arms (section 5.1).

## 9. What was not measured

- **Effect and other libraries.** Only upstream's own source (`apps/server/src`, `packages/*/src`) is in the data.
- **Five `packages/shared` files** load before the setup file and have no data: `HostProcess.ts` and four `testing/` helpers.
- **Files no test loads** (41 in the scope, section 3) have no line data at all, not even code lines.
- **Branches.** V8 block counts were reduced to lines. A line with a taken and an untaken branch counts as run; which branch is not kept. The raw block data was not committed.
- **Races.** Three Codex runs and two of the others. A branch that a race takes rarely may be missing from all of them. Per-test sets moved by up to about 100 lines between runs (section 1).
- **Other upstream tests.** Only the nine replay files, which produce the answer key. `ThreadFork`, `ProviderSwitch`, `OrchestratorReplayRecovery` and the rest were not run.
- **Platform.** Linux x64 only; the answer key was made on macOS. Platform branches (for example path handling) may differ.
- **Need versus run.** Section 1, last paragraph: coverage shows what the answer key can check, not what production needs.

## 10. Exactly what was run and read

Run, in a private worktree of upstream at the pinned commit: `apps/server/src/orchestration-v2/testkit/{Codex,Claude,AcpRegistry,Cursor,Fx,Kiro,Muse,OpenCode,Pi}ReplayFixtures.integration.test.ts` with `pnpm exec vp test run`, through `verifier/coverage/tools/run.sh`; vitest's `coverage-v8` provider once on `codex/simple` to check the line definition.

Read in upstream, for sections 5 to 7: `Orchestrator.ts` 3276–3300, 17885–17902, 18408–18418, 19093–19110; `EventSink.ts` 296–330, 466–500, 536–562, 620–630, 686–731, 860–872, 1030–1140; `EventStore.ts` 100–156; `persistence/OrchestrationEventStore.ts` 191–205, 316–327, 400–560; `CheckpointService.ts` 160–270, 862–880; `CheckpointRollbackService.ts` 260–275, 340–360, 460–482; `ProviderSessionManager.ts` 2510–2520 and the declaration lines of `releaseIfStillIdle`; `EffectWorker.ts` 362–370; `ProjectionStore.ts` 1718, 5744–5790; `testkit/ProviderReplayFixtures.ts` 125–231; `testkit/OrchestratorScenario.ts` 236–320, 600–700, 775–807; `testkit/DeterministicRuntime.ts`; `testkit/CodexReplayFixtures.integration.test.ts`; the Effect and vitest sources named in section 6 and `vitest` 5.1.1 `dist/module-evaluator.js` 215–262, `dist/chunks/index.ER9afepi.js` 1070–1255, `dist/chunks/index.C7Nn66Gy.js` 540–560 and 840–855, `dist/chunks/init.dGO4K2C0.js` 20–40 (how vitest runs modules and when it sends source maps). Function names in the tables were found with upstream's TypeScript parser (`typescript` 6.0.3).

Read in talia: `verifier/upstream-dump/TaliaDump.ts`, `ProviderReplayFixtures.patch`, `run.sh`; `verifier/expected/*/` (the `checkpoint.rollback` commands and the sequence numbers of `storedEvents`).
