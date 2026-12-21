> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 58/76 (76%) of cited lines unchanged, 32% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Turn start, thread launch, thread management, settlement, message intake
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: apps/server/src/orchestration-v2/ProviderTurnStartService.ts, ThreadLaunchService.ts, ThreadManagementService.ts, ThreadSettlementService.ts, ThreadMessageIntake.ts, all read in full
- Pass: second pass

All paths are relative to the upstream repo root. Unless a path is given, a file name such as
`ProviderTurnStartService.ts` means `apps/server/src/orchestration-v2/<file>`. Line references
(`file:line`) point at that commit.

## Corrections to the first pass

The first pass assumed some things these files do not do:

- **ThreadLaunchService does no title generation.** The launch only passes `titleSeed: input.title`
  on the initial message when `generateTitle` is true (`ThreadLaunchService.ts:1605`). Whatever
  generates the title runs elsewhere.
- **ThreadManagementService has no archive or delete paths** and cleans up no worktrees, sessions
  or attachments. Its `dispatch` adds only legacy-transcript loading and a provider-instance
  enabled check (`ThreadManagementService.ts:841-845`). Worktree removal on cancelled or failed
  launches lives in ThreadLaunchService (`ThreadLaunchService.ts:1249-1345`).
- **ProviderTurnStartService builds no system prompt.** It assembles the user prompt text (sender
  note, composer context, output-schema instructions, restart note, inline history and side-chat
  summary) and resolves a runtime policy. It does not build system prompt sections. `startTurn`
  itself is called from RunExecutionService, which this pass did not read.
- "10 sites that write events directly" holds: there are exactly 10 in ProviderTurnStartService.
  Two of them are **not** guarded (#5 and #9 below). ThreadLaunchService has one more unguarded
  direct write (`recordBranchRenameFailure`, `ThreadLaunchService.ts:396-434`).

---

## 1. Structural map

### ThreadMessageIntake.ts (358 lines)

| Lines | Function | What it does |
|---|---|---|
| 22-43 | `dispatchWasNotAccepted` | Lists the error tags known to come before `commitCommand`. Only these release claimed attachments; any other dispatch error may come after a commit. |
| 44-45 | `isOrchestratorError`, `isThreadManagementError` | Schema guards. |
| 47-65 | `releaseUnusedClaims` | Releases claimed paths except those of accepted attachments (and their `${path}.txt` sibling). |
| 72-93 | `withGuestAttachments` | For `message.dispatch` with `guestMessageId`, replaces the attachments with those of the matching pending guest message (or `[]`). Reads the thread snapshot window with `rowLimit: 1`. |
| 100-124 | `withQueuedAttachmentsOnSignOutText` | For a `queued-run.edit` whose text is a provider sign-out prompt and has no `attachments`, coming from a caller without `providers:manage`. A receipt replays. Otherwise it reads the queued run's message attachments. None means an authorization error; some means it carries them on the edit. |
| 131-281 | `dispatchCommand` | The intake path (section 6). |
| 283-296 | `sendToThread` | Claims pending attachments, then `ThreadManagementService.sendToThread`; releases claims afterwards. |
| 298-358 | `launchThread` | Validates attachment limits, claims uploads (requires `threadId`), then `ThreadLaunchService.launch`; releases claims afterwards. |

### ThreadSettlementService.ts (1,034 lines)

| Lines | Function | What it does |
|---|---|---|
| 59-60 | constants | `DAY_MS`, `SETTLE_SCRIPT_SLOT_TIMEOUT = "5 minutes"`. |
| 62-84 | `toMillis`, `latestMillis`, `threadActivityAtMs` | Activity time = latest of the latest user message, run requested, run started and run completed; else `createdAt`. |
| 86-98 | `pullRequestMatchesProject` | Compares canonical repository keys. |
| 100-112 | `branchPullRequestKey` | Key from a PR URL, else from `repositoryKey` + number. |
| 119-124 | `linkTerminalAtMs` | Merged or closed time, else -Infinity. |
| 127-135 | `settlementPullRequestLinks` | Visible links, excluding links added after the PR already merged or closed. |
| 138-160 | `threadHasQueuedTurnStart` | True if the latest user message is within `QUEUED_TURN_START_GRACE_MS` (absolute age, which bounds skew both ways) and no run was requested, started or completed after it. False if status is `failed`. |
| 162-183 | `pullRequestSettles` | A closed PR (or a merged one with `autoSettleOnMerge`) settles if its terminal time is at or after max(createdAt, latestResumingMessageAt). |
| 185-200 | `isAutoSettlementCandidate` | Candidate rules (section 5). |
| 203-233 | `isSnoozed` | Mirrors the client's `effectiveSnoozed`. |
| 235-287 | `resolveAutoSettlementAt` | Returns the settledAt timestamp or null. |
| 289-295 | `ThreadSettlementServiceV2` | Service tag: `start`, `drain`. |
| 297-306 | `autoSettlementConfigured` | Any global or per-project auto-settle setting is on. |
| 308-330 | `autoSettlementSettingsKey` | Stable JSON key used to detect settings changes. |
| 332-1034 | `make` | Contains everything below. |
| 343-361 | state | `shellClosedThreads`, `quietOpenReadAt`, `quietPausedAtMs`, `pauseQuietReads`. |
| 368-742 | `sweep(mergedPullRequest, threadId?)` | One settlement sweep. |
| 392-447 | `settleThread` (inside `sweep`) | Per-thread decision, then dispatches `thread.auto-settle`. |
| 552-571 | `wouldSettle` | Whether any thread in a group would settle with a given PR state. |
| 573-682 | `pullRequestFor` | PR lookup per group (linked reference, or branch lookup through git). |
| 685-699 | `scheduledLookups` | Rate-limits scheduled branch lookups through `noPullRequestRechecks`. |
| 744-757 | `runSweep` | Runs `sweep` with `BackgroundGitWork`; logs failures. |
| 758-771 | full-sweep worker | A drainable worker plus a `fullSweepPending` flag (at most one follow-up). |
| 772-797 | `sweepThread`, `enqueueThread` | Per-thread sweeps, 8 at a time, states queued, running or rerun. |
| 806-905 | `runSettleScript` | Runs a settle script (section 5). |
| 907-935 | `cleanUpSettledThread` | Queues the settle script, closes terminals, runs the script. |
| 937-987 | `processEvent` | Maps domain events to sweeps. |
| 989-1028 | `start` | Forks the background loops. |

### ThreadLaunchService.ts (1,949 lines)

| Lines | Function | What it does |
|---|---|---|
| 77 | `BRANCH_NAME_TIMEOUT = "20 seconds"` | |
| 79-92 | `ThreadLaunchWorkspaceStrategy` | One of `root{branch?}`, `existing_worktree{worktreePath, branch?}`, or `worktree{baseRef, branch?, startFromOrigin?, repositories?}`. |
| 94-136 | `ThreadLaunchInitialMessage`, `ThreadLaunchInput` | Includes `reuseExistingThread`, `generateTitle`, `titleRenamed`, `importedNativeThread`, `linkOrigin`, `delegatedFrom`, `workflowRun`, and `outputSchema` on the message. |
| 138-159 | `PreparationInput`, `ThreadLaunchPreparationInput`, `ThreadLaunchResult` | |
| 161-254 | errors | `ThreadLaunchError` (operations: resolve-project, read-receipt, generate-metadata, provision-worktree, run-setup-script, create-thread, update-thread, dispatch-message, release-run, fail-run), `BaseRefError`, `BranchExistsError`, `BranchConflictError`, `NotRepositoryError`, `RepositoryUnusableError`. |
| 256-306 | service shape | `launch`, `checkWorktreeBase`, `isNonGitProject`, `childWorktreeRepositories`, `resolveClientWorkspaceStrategy`, `retryPreparation`, `prepareRun`. |
| 310-317 | `failureDetail` | "Workspace preparation failed during …" message. |
| 340-343 | `launchBranch` | A root launch with no branch uses `git.currentBranch`. |
| 344-346 | `preparationScope`, `scheduledLaunches` | Scope for background preparation; an in-memory set of command ids. |
| 360 | `maxRuntimeMode` | The managed-policy limit, fixed for the server's life. |
| 367-385 | `projectCommandsFor` | Whether project code (setup scripts, task-folder commands) may run. Re-evaluated before each piece of project code. |
| 388-394 | `askedByAgent` | An agent asked for this run if the message (else the thread) was created by `agent`. |
| 396-434 | `recordBranchRenameFailure` | Direct `eventSink.write` of a `system_notice` turn item, with no guard. |
| 436-439 | `readReceipt` | |
| 441-463 | `validateReusableThread` | A reused thread must be in the same project, not archived or deleted, with no messages and no runs. |
| 465-563 | `checkWorktreeBase` | Pre-flight checks for a worktree launch (missing repository, then base ref, then branch exists or conflicts). |
| 565-577 | `isNonGitProject` | `checkpointStore.isGitRepository` is false. |
| 585-626 | `worktreeFallbackBase` | Falls back to the remote default branch (fetched), then the tracking ref (only if the fetch failed), then the current branch, then HEAD. |
| 628-641 | `worktreeIsShared` | Another thread (archived included) has a worktree path under this root. Compared by real path. |
| 643-1346 | `prepareInBackground` | The workspace pipeline. |
| 1348-1424 | `failPreparedRun` | Dispatches `prepared-run.fail`, retrying on storage failure. |
| 1426-1439 | `reservePreparation`, `releasePreparation` | |
| 1441-1490 | `schedulePreparation` | Holds the workspace, forks preparation, and races it against interrupt events. |
| 1492-1808 | `launch` | |
| 1810-1834 | `prepareRun` | |
| 1836-1863 | `retryPreparation` | |
| 1865-1910 | `scheduleRunPreparation` | |
| 1912-1921 | `resolveClientWorkspaceStrategy` | A person's worktree request in a non-git project folder with no task plan becomes `root`. |
| 1923-1936 | `childWorktreeRepositories` | Repositories of the parent's task folder; fails if none is left. |

### ThreadManagementService.ts (2,196 lines)

| Lines | Function | What it does |
|---|---|---|
| 83 | `ThreadManagementSendMode` | `auto`, `queue`, `steer` or `restart`. |
| 90-114 | `withCreationProvenance` | Removes `linkOrigin`, `delegatedFrom`, `initialMessage` and `workflowRun` from a client's `thread.create` (only the server may set them) and stamps `createdBy`/`creationSource` on create, message, fork, merge-back and delegated-request commands. |
| 116-151 | `existingThreadIdsForCommand` | Threads whose legacy transcript must be loaded first. `thread.create`, `thread.visit` and `thread.mark-unread` load none. |
| 234-415 | errors | Includes `ThreadManagementProviderInstanceDisabledError` and `ThreadManagementWorktreeRestoreError`. |
| 419-572 | `ThreadManagementServiceShape` | |
| 579-629 | `ACTIVE_RUN_STATUSES` (`preparing`, `starting`, `running`, `waiting`), `isActiveRun`, `isTerminalRunStatus`, `latestRun`, `latestActiveRun`, `latestSteerableRun` | A run is steerable when it is `running`, has an active attempt, and that attempt's provider turn is `running`. |
| 631-634 | constants | `SETTLE_AFTER_RUN_WAIT_MS` = 24 h, `FORCE_STOP_REASON`, `FORCE_STOP_RELEASE_WAIT = "10 seconds"`. |
| 647-666 | `assertProviderInstanceEnabled` | Skipped if a receipt exists; otherwise checks `resolveProjectProviderInstanceEnabled`. |
| 668-681 | `isProviderInstanceEnabledForProject`, `hasReceipt` | |
| 683-740 | legacy transcript wrappers | `ensureLegacyTranscript`, `ensureProjectionTranscript`, `ensureCommandTranscripts`, `getThreadProjection`, `getCheckpointContext`, `getThreadSnapshot`. |
| 742-777 | `getThreadTranscript` | Limited to 2 concurrent exports; size checked against `PROVIDER_SEND_TURN_MAX_FILE_BYTES`. |
| 786-839 | `assertDispatchTargetEnabled` | |
| 841-845 | `dispatch` | `ensureCommandTranscripts`, then `assertDispatchTargetEnabled`, then `orchestrator.dispatch`. |
| 847-871 | `getProjectThreadRecords` | Fails with not-found if the project differs or the thread is deleted. |
| 873-895 | `listProjectThreads` | Hides side chats; without subagents, hides unlisted lineages and delegated app threads. |
| 897-1036 | `sendToThread` | |
| 1038-1103 | `submitRunOutput` | |
| 1105-1303 | `waitForThread` | |
| 1305-1444 | `settleAfterRun` | |
| 1446-1464 | `settleThread` | |
| 1466-1543 | `interruptThread` | |
| 1545-1724 | `forceStopThread` | |
| 1726-1810 | `stopWorkflow` | |
| 1812-1865 | `awaitBackgroundTasks` | |
| 1868-1917 | `childNeedsStop` | Mirrors what `thread.stop` would change. |
| 1919-2017 | `stopDelegatedTasks` | Recursive over child threads. |
| 2019-2134 | service object | Many plain pass-through reads, most wrapped in `ensureProjectionTranscript`. |
| 2137-2160 | `layerThreadWorktreeRestoreNoop` | |
| 2162-2172 | `layerLegacyV1ThreadImporterNoop` | |
| 2174-2196 | `layer` (with both no-op layers), `layerWithLegacyImporter` | |

### ProviderTurnStartService.ts (3,077 lines)

| Lines | Function | What it does |
|---|---|---|
| 101-118 | `ProviderTurnStartError`, `WorktreeSetupScriptFailedError` | |
| 121-126 | `NON_COMPLETING_TERMINAL_RUN_STATUSES` | `failed`, `interrupted`, `cancelled`, `rolled_back`. |
| 128-158 | `abandonedProviderTurns` | Provider turns still `running` that belong to an earlier non-completing run (any of its attempts) on the same provider thread. |
| 164-199 | `findBaselineSourceOrdinal` | The earlier run whose ready end checkpoint is still the baseline, used when every run since is a queued message promoted into it as a steer. |
| 201 | `CUT_TURN_SETTLED` | |
| 208-243 | `unsettledStoppedProviderTurn` | The latest delivered cancelled or interrupted provider turn on this native thread whose kept or dropped state is unknown. |
| 258-272 | `PROMPT_REFUSAL_TAGS`, `refusedBeforePrompt` | Claude errors meaning the prompt was never read. Also `ProviderAdapterTurnStartError.refusedBeforePrompt`, and Claude "query ended before turn". |
| 275-279 | `outcomeUnknown` | `CodexAppServerUnresponsiveError`: the provider may have acted, so never retry. |
| 283-300 | `nativeSessionLoadFailed` | ACP `session/load` or `session/resume` request errors, or lost ACP connections. |
| 307-349 | `nativeSessionMissesKeptTurns` | Whether a provider that cannot truncate (roll back its conversation) lost the conversation kept before this run. |
| 352-361 | `ProviderTurnStartRunStateMissingError` | |
| 363-378 | constants | `RESUME_PROMPT = "Continue where you left off."`, `START_GAVE_UP_MESSAGE`, `startFailureMessage`. |
| 380-398 | shape | `start({threadId, runId, willRetry?})`, `failStartingRun({threadId, runId, attemptId, rootNodeId, message?})`. |
| 442-522 | `makeRunControls` | Callbacks passed to run execution: `isCurrentAttemptInStatus`, `shouldStartProviderTurn` (the attempt is `running`), `shouldFinalizeRun` (`starting` or `running`), `hasUnpairedRunInterruptRequest`, `hasWorkspaceMoved`, `loadUnsettledWork`, `loadRunInterruptReason`, `loadInheritedBackgroundTurnItems`. |
| 524-573 | `makeDeliverySession` | Wraps the session so its first `startTurn`/`resumeTurn`/`compactThread` goes through `startWithHandoffs`, and later ones go straight to the session. |
| 575-672 | `settleRunBeforeStart` | Ends a run before any provider turn (direct write #1). |
| 674-2947 | `start` | The turn start (section 2). |
| 2949-3028 | `startWithWorkspaceLease` | The public `start`. |
| 3031-3074 | `failStartingRun` | |

---

## 2. Turn start (ProviderTurnStartService)

### Entry: `startWithWorkspaceLease` (`ProviderTurnStartService.ts:2949-3028`)

1. Reads the thread (`getThreadRecords(threadId, [])`). The working directory is `thread.worktreePath`, else the project's `workspaceRoot`, looked up with `includeDeleted: true` (2960-2965).
2. `startSettled` = `start(input)`; if that returns `CUT_TURN_SETTLED`, run `start` exactly once more (2967-2973). Comment: "Settling a turn a restart cut off changes what a start reads."
3. Wraps it in `withTurnStartReservation(fs, path, resolve(cwd), …)`, and, when the thread has a worktree, also `withWorkspaceLease(resolve(worktreePath), …)` (2974-2983). Comment (2958-2959): "Storage cleanup removes worktrees under the same lease. Only startup holds it; the provider turn runs after it is released."
4. If `start` returned `{worktreeSetup}`, that runs after the lease is released (2984-2985). Otherwise the returned run-execution effect runs, and any non-interrupt failure after the running write is only logged ("Run execution failed after starting"). Run execution owns finalization from then on, so a later failure must not settle a replacement attempt that steering committed (2986-3000).
5. Non-interrupt failures before that become `ProviderTurnStartError{runId, cause, attemptId?, rootNodeId?}`, using the captured starting run (3001-3018).

### `start` in 19 steps (`ProviderTurnStartService.ts:674-2947`)

1. **Load and check** (683-691). `projectionStore.getTurnStartContext(threadId, runId)`. A missing run is an error. Status other than `starting` returns quietly. `captureStartingRun(run)`.
2. **Gather records** (692-854). Root node, active attempt, provider thread, user message, checkpoint scope. Subagent-result transfers are excluded from history (older versions stored subagent replies as handoffs, 701-706). Fork transfers into this thread. `contextBoundaryOrdinal`. Rewind-boundary handoff detection (`findProviderHandoffAtRewindBoundary`, `rewoundHandoff`, `deferredRewoundHandoff`; slash commands defer inline delivery). `isPendingForRun` (786-814) selects `ready` handoffs: those targeting this run, or targeting earlier failed, interrupted or cancelled runs on the same provider thread (unless already injected or inline from known provider threads), or completed slash-command runs with no delivery. Side-chat handoffs are split out (815-833). `nativeForkTransfer` = a pending, unresolved fork transfer for this run (834-841). Missing root node, attempt, provider thread, `providerSessionId`, message or checkpoint scope fails with "missing its execution projection state" (842-854).
3. **Retire carried side-chat handoffs** when the run is fresh-context and not a scheduled fresh run: write them as `superseded` (855-879). Direct write #2. An uncommitted write returns.
4. **Manual resume** (880-889). `manualResume` = `manualContinuationOfRunId` is set and the attempt reason is not `steering_restart`. `unsentManualContinuationSource` may give an earlier unsent message. `providerMessage` = that message, else the run's own.
5. **Length limit** (921-945). If `expandAssistantCitationsForProvider(text).length > PROVIDER_SEND_TURN_MAX_INPUT_CHARS` (120,000), settle `failed` with "Message is too long" (signal `expanded-input-too-long`).
6. **Slash commands with no attachments** (946-1046). `/compact` with no conversation is an empty compaction. Otherwise `providerAuth.tryHandlePromptCommand` runs against the last native thread's provider instance ("account commands still target the last native session", 952). `sentByPerson` = created by `user` and not scheduled. An empty compaction, an auth failure or a handled sign-out settles the run before start: failed with an error item, or completed with a `command_execution` item "Provider signed out". The provider thread status is reset to `idle`/`not_loaded`, or kept at `error`.
7. **Worktree restore** (1047-1116). `restoreMissingWorktree(thread)`. On failure: if `willRetry`, propagate. Otherwise settle with signal `worktree-recreate-failure`; if the folder is still missing, use code `WORKSPACE_MISSING_ERROR_CODE`. If a folder was recreated or setup is still pending (`markSetupPending`/`pendingSetup`), return `{worktreeSetup}`. That runs `worktreeRestore.runSetupOnce(path, setupScripts.runForThread(...))`. An async script is detached. A synchronous non-zero exit raises `WorktreeSetupScriptFailedError`. Then `setupDone`. Setup failure settles with `worktree-setup-failure`; success re-enters `startWithWorkspaceLease`. Comment (1072): "Opening the setup terminal takes its own workspace lease."
8. **Inherited background items** (1117-1144). `getInheritedBackgroundTurnItems`. Failure propagates if `willRetry`, else settles with `runtime-recovery-read-failure`. Builds `runControls`.
9. **Runtime policy** (1146-1164). `runtimePolicy.resolve({thread, modelSelection})`. `RuntimePolicyAboveCeilingError` settles with `runtime-mode-above-ceiling`; other errors propagate. Then re-checks the attempt is still `starting`.
10. **Abandoned provider turns** (1165-1225). If any: when `providerSessions.get(sessionId)` is live, call `liveSession.interruptTurn({providerThread, providerTurnId, requestRuntimeRestart: true})` on the latest one. Failure propagates if `willRetry`, else settles with `provider-turn-recovery-failure`. Then write every abandoned turn as `interrupted` (direct write #3). The local `providerTurns` copy is patched.
11. **Baseline** (1226-1244). `findBaselineSourceOrdinal`, then `runExecution.forkBaseline({appThread, run, checkpointScope, sourceOrdinalWithinScope})`. This is an effect awaited later. Comment: "Opening a session does not prompt the provider, so the workspace is still unchanged."
12. **Open the session** (1245-1291). `brokenNativeThread` = provider thread status `error`. `opensFreshSession` = broken, has a native ref, and the session is not live. `providerSessions.open({threadId, providerSessionId, modelSelection, runtimePolicy, expectedDriver, resumeFromSession?, initialNativeThreadId? (omitted when broken), initialProviderItemIdentityVersion?})`. Failure: propagates if `willRetry` unless it needs sign-in (`ProviderAdapterOpenSessionError.requiresSignIn`) or the workspace is missing (`ProviderWorkspaceMissingError`); otherwise settles with `provider-session-open-failure`. Re-checks `starting`.
13. **Empty compaction after open** (1292-1337). The session has no `injectHistory`, the message is `/compact`, and a `full_thread_summary` handoff is not delivered to this native thread: settle failed with a `compaction` item "Nothing to compact yet".
14. **Cut turns** (1338-1425). Start from `unsettledStoppedProviderTurn`. While `session.nativeTurnKept` is defined and returns false (errors count as false), collect the turn and step back to the earlier one. If any were dropped: write each dropped provider turn with `promptDropped: true`, and remove `delivery` from inline handoffs delivered to this native thread that targeted a dropped run or were updated since the earliest cut attempt started (direct write #4). Then await `baseline` ("The restarted start captures the same baseline; never let the two write at once") and return `CUT_TURN_SETTLED`.
15. **Prompt text** (1441-1505). `messageText = withMessageSenderNote(providerMessage, projectComposerContextForProvider({text, records}))`. `slashCommand = isSlashCommandMessage`. `goalCommand` applies only if the driver is `codex`, `claudeAgent`, or supports native goals. `userText` = `messageText`, plus `outputInstructions(run.outputSchema)` unless there is no schema, it is a goal command, or it is a provider command. `noteContinuation = isRestartNoteContinuation(...)`. `restartNote` = the restart-cancelled background work note plus the stopped delegated tasks note. Stopped tasks are read only if a Stop disposed some; a failed read fails the start. Token cap = `handoffTokenCapConfig`, falling back to `DEFAULT_HANDOFF_TOKEN_CAP` (16,000).
    - `handoffContextForThread` (1509-1662) computes context usage for the handoff (same native thread, same model selection, telemetry reuse through `session.canReuseContextUsage`, `session.getModelContextWindow`), delivered and covered item ids, accepted attempts, native and legacy input run ids, missed runs, and a lazy `budget` (`handoffBudget`, using `getTurnStartHistory` for an estimate when usage is unknown).
    - `prepareRetryHandoff` (1663-1723) builds a `delta_since_target_last_seen` handoff of missed runs' items (none if the resume already fell back, unless there is a rewound handoff), plus missed attachments from runs after the last accepted non-slash prompt.
    - `prepareRecoveryHandoff` (1724-1769) builds a `full_thread_summary` with transfer type `provider_resume_fallback`, cached.
    - `withRecoveryHandoff` (1771-1781) orders it as: earlier pending handoffs, then the summary, then this run's handoffs.
    - `recoveryRecords` (1787-1873) produces the handoff, a `handoff` turn item "Recovered context" at a `run_start` position, and `context-handoff.updated` + `context-transfer.updated` events.
16. **Load the provider thread** (1879-2355):
    - **(a) Native fork** (1880-2085). Read the source thread. If the source run is completed or waiting, and the source is not busy (or `canForkBusySourceNatively`), call `session.forkThread(...)` (rolled-back turns excluded). If that fails: propagate when `willRetry`; otherwise log, record the failure and fall through. Build a portable `full_thread_summary` handoff from the source history, call `session.ensureThread` (with `forceNewNativeThread` and a cleared native ref if the fork failed), and write the handoff, transfer `resolved_portable` and an optional "Native fork failed" `system_notice` (direct write #5, **unguarded** `eventSink.write`, 2016).
    - **(b) No native ref** (2086-2098). `session.ensureThread({..., existingProviderThread: providerThread})`. Comment: "Pass the stored provider row for adoption; adapter-minted duplicates make activeProviderThreadId flap."
    - **(c) Resume** (2099-2354). Skip the resume (treat it as failed) if delivery is uncertain (a pending delivery to this native id), `nativeSessionLacksKeptTurns` (the provider cannot roll back its conversation and kept turns are missing), or `rejectedHistory` (Codex only: the previous accepted run failed, was interrupted or cancelled on this native thread with an `invalid_encrypted_content` error; "The native resume RPC can succeed while persisted input still rejects every turn"). Rejected history with pending background work fails via `ContextHandoffBackgroundWorkError`. Otherwise call `session.resumeThread({providerThread, threadId, modelSelection, runtimePolicy, importedNativeSession})`.
        - On success: a dry-run `deliverContextHandoffs(persist: no-op)` checks whether the handoffs fit the budget. If they fit, return. If not, try a fresh thread with the recovery handoff. If that does not fit either, keep the resumed thread. If it fits but the session has pending background work, fail.
        - Then (failure, or a fresh session that fits): re-check `starting`. `ProviderAdapterThreadInUseError` or an unknown outcome fails the start ("A fresh session would split the conversation"). Log "Recovering provider context in a fresh native session" with a reason.
        - Unless the provider thread is already `error`, write it as `error` (direct write #6, 2271). Comment: "Until a replacement starts, a retry must not resume or prompt the abandoned native session."
        - `providerSessions.forgetLoadedProviderThread`, then `session.ensureThread({existingProviderThread: {...providerThread, nativeThreadRef: null}, forceNewNativeThread unless opensFreshSession && the resume failed})`.
        - If the replacement has the same native id, forget it and settle with `provider-thread-load-failure` (never retried).
        - Otherwise write `recoveryRecords().events` (direct write #7, 2343), set `effectiveHandoffs`, `resumeFellBack = true` and `recoveryTurnItem`.
    - `loadFromProvider` (1426-1440): failure propagates if `willRetry` and the outcome is not unknown, otherwise settles with `provider-thread-load-failure`.
17. **Native resume unavailable** (2356-2395). Re-check `starting`. Compute `carriesPendingContext` (handoffs, retry handoffs or attachments, side chat, restart note, note continuation). A manual resume with no unsent message, no `session.resumeTurn` and no pending context settles with `resume-unsupported`.
18. **Running transition** (2396-2590). Build `runningProviderThread` (status `active`, context usage, first and last run ordinals, handoff ids, `forkedFrom` cleared on fork fallback), `runningRun` (status `running`, `startedAt`, `contextHandoffId` for a rewound handoff), `runningAttempt` (`nativeThreadId`, `startedModes`), `runningRootNode`. Events: `provider-session.updated`, `provider-thread.updated`, the fork transfer `consumed` (`native_fork`) when it applies, the recovery turn item, `run.updated`, `run-attempt.updated`, `node.updated`, plus moved rewound-handoff and user items (2534-2580). One guarded write (direct write #8). Uncommitted means return.
19. **Hand over to run execution** (2591-2946). `deliverySession` = `makeDeliverySession(session, startWithHandoffs)` if `carriesPendingContext`, else `session`. Return `runExecution.startRootRun({commandId: "command:effect:provider-turn.start:<runId>", appThread, providerSessionId, session, run, rootNode, checkpointScope, providerThread, attempt, attemptId, baseline, recoverLostNativeSession, loadInheritedBackgroundTurnItems, relatedThreadIds and relatedProviderThreadIds (routable subagents), providerTurnOrdinal (max + 1), resume, nativeThreadHasTurns, the run controls, loadDroppedInlineHandoffs, loadUnsettledWork, message {messageId, text: userText, attachments, createdBy, creationSource, scheduledTaskId?, senderThreadId?}, modelSelection, runtimePolicy})`.
    - `startWithHandoffs` (2623-2768):
      1. `deliverContextHandoffs({handoffs: effective + retry, deferInline: compact or slash, providerThread, runId, budget, alreadyDeliveredItemIds, inject: session.injectHistory?, persist: persistHandoff})`.
      2. Re-check `running`.
      3. Record `inlineDeliveredHandoffs` (retry handoffs as `superseded`, plus the side chat) **before** the start.
      4. Context = delivered context + side-chat summary + restart note. `missedAttachments` are prepended. `prompted` = there is context or missed attachments. A prompted resume with empty text uses `RESUME_PROMPT`.
      5. Call `session.resumeTurn` (unprompted resume) or `startTurn`/`compactThread`, with text `withInlineContext(context, requestText)` (raw `userText` for slash commands) and `inlineContextLength`.
      6. On a prompt-refusal or native-load error, run `delivery.unsent` to restore the handoff markers.
      7. Under `inlineDeliveryLock`, unless `promptDroppedOnTerminal`, record `delivery.delivered` and the side-chat inline delivery (direct write #9, `persistHandoff`, unguarded). Failures are only logged: "After provider acceptance, failed delivery bookkeeping must not stop live ingestion."
    - `recoverLostNativeSession` (2771-2881): if the start (not the resume) found the native session gone, nothing was prompted, the resume did not already fall back, the outcome is known, the run is `running` and there is no pending work, then `ensureThread({forceNewNativeThread: true})`. Write the recovery events, the updated provider thread and the attempt's `nativeThreadId` (direct write #10, guarded on `running`), switch `deliveryTarget`, and call `startWithHandoffs` again.

### The 10 direct event writes in ProviderTurnStartService

| # | Line | Purpose | Guard |
|---|---|---|---|
| 1 | 655 (`settleRunBeforeStart`) | turn-item (error, compaction or command_execution) + run, attempt and node to `completed`/`failed` + optional provider-thread. Then `turnAnalytics.runSettled` if committed. Used by steps 5, 6, 13, every `settleStartFailure` signal, and `failStartingRun`. | `writeIfRunCurrent` attempt + `starting` |
| 2 | 861 | Retire side-chat handoffs (`superseded`). | attempt + `starting` |
| 3 | 1213 | Abandoned provider turns to `interrupted`. | attempt + `starting` |
| 4 | 1377 | Cut turns `promptDropped`; inline handoff deliveries removed. | attempt + `starting` |
| 5 | 2016 | Fork portable fallback: handoff + transfer `resolved_portable` + optional notice. | **none** (`eventSink.write`) |
| 6 | 2271 | Provider thread status to `error` before replacement. | attempt + `starting` |
| 7 | 2343 | Recovery handoff + `provider_handoff` transfer. | attempt + `starting` |
| 8 | 2581 | Running transition (session, provider thread, transfer, items, run, attempt, node). | attempt + `starting` |
| 9 | 2597 (`persistHandoff`) | Handoff delivery bookkeeping. | **none** |
| 10 | 2820 | Lost-native-session recovery. | attempt + `running` |

`settleStartFailure` signals: `worktree-recreate-failure`, `worktree-setup-failure`, `runtime-recovery-read-failure`, `runtime-mode-above-ceiling`, `provider-turn-recovery-failure`, `provider-session-open-failure`, `provider-thread-load-failure`, `resume-unsupported`. Other signals: `expanded-input-too-long`, `empty-compaction`, `provider-sign-out`, `provider-turn-start-failure` (in `failStartingRun`).

### Adapter and session calls, in order
`providerSessions.get` → `interruptTurn` (abandoned turn) → `providerSessions.isLive` → `providerSessions.open` → `session.nativeTurnKept` (loop) → `forkThread` / `ensureThread` / `resumeThread` → `hasPendingBackgroundWorkForThread` (or `hasPendingBackgroundWork`) → `providerSessions.forgetLoadedProviderThread` → `ensureThread(forceNewNativeThread)` → (in budgeting) `getModelContextWindow`, `canReuseContextUsage` → hand over. Inside run execution, the first start goes through the delivery wrapper: `injectHistory` → `startTurn` / `resumeTurn` / `compactThread`.

### Failure handling and retries
- `willRetry: true` makes recoverable failures propagate instead of settling the run (1049, 1125, 1189, 1279, 1431, 1951). The caller (the effect worker, not read) retries. When it gives up, it calls `failStartingRun` (3031-3074): reread, verify the run is still `starting` with the same attempt and root node, then `settleRunBeforeStart` with "Turn failed to start" / `START_GAVE_UP_MESSAGE`.
- `outcomeUnknown` errors are never retried and never trigger a fresh session.
- Uncommitted guarded writes always return quietly, because another writer won.

---

## 3. Thread launch (ThreadLaunchService)

### Entry
The `launchThread` RPC reaches `ThreadMessageIntake.launchThread` (attachment claims), then `ThreadLaunchService.launch`.

### `launch` (`ThreadLaunchService.ts:1492-1808`, `Effect.uninterruptible`)
Comment: "The message commits a preparing run that only this call schedules, so a caller that goes away must not stop the launch between the two."

1. A Scratch project's worktree request becomes `{type: "root"}` (1496-1500).
2. `rejectCommandsDuringClone` (1501-1504). Resolve the project, or fail "Project not found."
3. `reuseExistingThread` without a `threadId` is an error.
4. Read the launch receipt. `threads.assertProviderInstanceEnabled` (skipped when a receipt exists).
5. Thread id = `input.threadId`, else the accepted `thread.create` receipt's thread id, else allocate (1529-1541). "Recover ids from accepted launch receipts before allocating; retries have no client id and new ids collide with receipts." When recovered from a receipt, the shell must exist in the same project.
6. A reused thread with no receipt goes through `validateReusableThread`.
7. Workspace strategy: root with no receipt goes through `managedFolders.folderForThread` and may become `existing_worktree` (1563-1578). `initialBranch` = `launchBranch`. `initialWorktreePath` for `existing_worktree`.
8. Initial message: `messageId` (allocated at ordinal 1 if absent), text, attachments, context, `scheduledTaskId`, `senderThreadId`, `outputSchema`, `titleSeed` (if `generateTitle`).
9. **Claim** (1607-1652). Either `thread.metadata.update{expectedEmpty: true}` (reuse), or `thread.create{..., branch, worktreePath, initialMessage: {...msg, workspaceStrategy}}`. A new thread's first message commits in the same command.
10. Verify the committed thread's project still matches.
11. If there is a message and no `run.created` came back, dispatch `message.dispatch{commandId: "<id>:initial-message", dispatchMode: {type: "defer_start", workspaceStrategy}}`. For agent launches it runs under `DispatchModeLimit{runtimeMode, interactionMode}`, because "An agent's launch can land on a thread that a replay, or a concurrent launch with the same key, created with broader modes." `messageWasAlreadyAccepted` comes from the receipt or `replayed`. No run means "accepted without a durable run" (1705-1711).
12. Schedule preparation if there is a run, or if there is no run and no receipt, and `reservePreparation` succeeds (1715-1787). If the run is no longer `preparing`, release the reservation. A retry prepares the **accepted** run's `workspacePreparation`, not the retry's own strategy (1730-1750), and reuses a bound worktree for root. `linkOrigin` comes from the committed thread. `askedByAgent` comes from the accepted run's message.
13. Return `{threadId, projection, resumed, sequence?}`. `resumed` is the message's accepted state; with no message it is receipt-or-replayed.

### `schedulePreparation` (1441-1490)
- For worktree or reused worktree: `setupTracker.holdWorkspace(threadId)` **before** forking ("so a message sent once the launch returns sees the pending worktree").
- With a run and a worktree: record `afterSequence`, require the run to be `preparing`, then `raceFirst(prepare, stream of run.updated for this run with interrupted/cancelled → interrupt)`.
- `onError` calls `failPreparedRun` (interrupt becomes "Worktree setup cancelled."). `ensuring` releases the workspace hold and the reservation. Forked in `preparationScope`.

### `prepareInBackground` (643-1346)
1. Resolve the project, else "Project no longer exists."
2. `setupTracker.begin`: worktree stages `fetch, checkout, submodules, setup-script, agent`; reused worktree stages `setup-script, agent`.
3. **Branch** (738-758). For a worktree with no requested branch: `buildTemporaryWorktreeBranchName(uuid)`. In `static` naming mode: `formatGeneratedBranchName(last 8 chars, {mode: "static", prefix})`. Otherwise `launchBranch`.
4. **Early LLM branch name** (763-775). If not reused, there is a message, it is a worktree or existing worktree, and the branch is temporary: fork `generateBranchNameFor` now (`textGeneration.generateBranchName` with the naming settings and the source-control writer or text-generation model selection; 20 s timeout; `exactName` when mode is `custom`).
5. **Worktree** (776-988):
   - `taskFolders.plan`. Dispatch `prepared-run.progress{commandId: "<id>:progress:worktree", phase: "worktree"}`.
   - With `startFromOrigin` and a repository project: `resolveWorktreeBaseRemote`, `fetchWorktreeBaseCommit` (stage `fetch`).
   - If the base doesn't resolve: `worktreeFallbackBase`, and the tracker's baseRef is updated.
   - Temporary branch with a prefix that exists as a branch (`refs/heads/a` when the branch is `a/b`): flatten it.
   - `git.createWorktree({cwd, refName: startRef, newRefName: branch, baseRefName, path: null}, {progress})`. `ref_not_found` becomes `ThreadLaunchBaseRefError`. Or `taskFolders.create({plan, branch, projectStart, baseBranch, startFromOrigin, projectCommands, projectProgress, onClaimed, onRepository})`.
   - Progress callbacks: `onWorktreeClaimed`, checkout percent, submodule start, disabled, line (path detail, clone-progress lines throttled to 1 per 1000 ms) and finished (`warning` on failure).
6. **Record the workspace** (990-1018). Not reused: dispatch `thread.metadata.update{commandId: "<id>:workspace", branch: recordedBranch, worktreePath}` uninterruptibly, then `workspaceRecorded = true`. "Do not rewrite reused worktrees; that could undo the original branch rename."
7. **Rename** (1020-1132). For a temporary branch with a message: join (or start) the name generation, then `git.renameBranch` or `taskFolders.renameBranch` (uninterruptible; `createdBranch` updated so a cancel deletes the right name). Then `thread.metadata.update{commandId: "<id>:branch-rename", expectedBranch, expectedWorktreePath}`. Then loop over the shell snapshot for threads sharing the worktree with the old branch, dispatching `"<id>:branch-rename:<threadId>"` ("Update parents first so children inherit names; reread each pass"). Failures are logged, and `recordBranchRenameFailure` writes a "Branch not renamed" notice when there is a run. Forked in `preparationScope`. If no rename applies, stop the name generation.
8. **Setup** (1134-1227). Dispatch `prepared-run.progress{"<id>:progress:setup", phase: "setup"}` when there is a run and a worktree. The script runs only if there is a worktree and `projectCommandsNow === "permitted"`: `setupScripts.runForThread({..., canWriteCommand, observeCompletion (tail lines to the tracker when tracked), project})`. A synchronous non-zero exit fails ("Setup script exited with …"). An async script's completion is forked and joined at the end ("Record the result when the script ends, not after the agent starts").
9. **Release** (1228-1248). Join `branchRename` ("The agent must start on the branch name the thread will show"). `markUncancellable`. Stage `agent` running. Uninterruptibly dispatch `prepared-run.release{"<id>:release"}`, set `workspaceReleased`, release the hold. Stage `agent` done. Await async setup. `finish(threadId, "done")`.
10. **On error** (1249-1345):
    - Stop name generation if no rename started. Finish the tracker as cancelled or failed with the detail. A cancel closes the setup terminal with `deleteHistory`.
    - If tracked, a worktree was created, and either (cancelled and not released) or not recorded: interrupt the rename and stop name generation.
    - Skip if `worktreeIsShared` ("An explicit launch can bind a repository inside a task folder during setup").
    - Remove: `git.removeWorktree(force)` + `deleteLocalBranch(force)`, or `taskFolders.remove({force, forget, deleteBranch})`, which fails if paths were kept.
    - Then dispatch `thread.metadata.update{"<id>:cancel-workspace", expectedWorktreePath, worktreePath: null, branch: null}`. "Keep the binding if removal fails so a retry can find the checkout."

`Orchestrator.ts:13723–14128` handles `prepared-run.progress`, `prepared-run.release`, `prepared-run.fail` and `prepared-run.retry`. These are command names, not event names: they write `turn-item.updated`, `run.updated`, `run-attempt.updated`, `node.updated` and `checkpoint-scope.created` as appropriate. `ws.ts:4154–4158` exposes the separate `subscribeWorktreeSetup` stream and `worktreeSetup.cancel` call; progress snapshots are not stored orchestration events.

### `failPreparedRun` (1348-1424)
Without a run it only logs. Otherwise it dispatches `prepared-run.fail{"<id>:fail", failure: validation_error, retryable: false}`. If that fails, unless it is an interrupt or the run is no longer `preparing` (a failed read counts as still preparing), it retries the dispatch with exponential backoff from 1 s capped at 30 s, with no limit, interruptible. "A full disk rejects this write as well, and nothing else moves the run out of 'preparing', so it would hold the thread's queue until a restart."

### Retry and re-preparation
- `retryPreparation` (1836-1863): `trackWorkspaceRetry`. If the run is `interrupted`, race `awaitWorkspaceRelease` against `retry.awaitStop` ("The interrupted preparation can still be removing its checkout"). Then, uninterruptibly, dispatch `prepared-run.retry` (with `WorkspaceRetryStopped`) and call `prepareRun`.
- `prepareRun` (1810-1834): requires the run to be `preparing` with a `workspacePreparation`, and a reservation. Then `scheduleRunPreparation`. A scheduling failure calls `failPreparedRun` with no persistence retry.
- `scheduleRunPreparation` (1865-1910): a worktree strategy where the thread already has a worktree and branch becomes `existing_worktree` + `reusedWorktree{baseRef}`. The initial message is rebuilt from the run's message.

### `checkWorktreeBase` (465-563)
Pre-flight for clients. Skipped for Scratch, accepted receipts, unknown projects, and non-repository task-folder projects. Errors in order: not a repository, or repository unusable (`checkpointStore.isGitRepository` fails); base ref unresolved (`:/text` and `-`→`@{-1}` are special-cased; `startFromOrigin` checks the remote; any matching ref passes; an unborn HEAD passes); branch exists; branch conflicts (`a/` prefix relation; skipped for temporary names).

### Transactional vs not
Each `dispatch` is its own transaction: create (with message), workspace metadata, progress, release, fail, rename updates, cancel-workspace. Not transactional: git and filesystem work, `setupTracker` state (in memory), `scheduledLaunches` (in memory), the background fibers in `preparationScope`.

---

## 4. ThreadManagementService

### Around `Orchestrator.dispatch` (`ThreadManagementService.ts:841-845`)
1. `ensureCommandTranscripts`: loads the legacy v1 transcript of the threads in `existingThreadIdsForCommand` (a no-op in the default `layer`).
2. `assertDispatchTargetEnabled` (786-839): a provider-instance check for `thread.metadata.update` with `continuation`, `message.dispatch` (the command's or the thread's model selection), `delegated_task.request` (parent's project), and `prepared-run.release`/`retry` (the run's `providerInstanceId`). Skipped when a receipt exists, "so settings cannot reject accepted retries".

No other validation, enrichment or fan-out. **There are no archive or delete paths and no cleanup of worktrees, sessions or attachments in this file.**

### `sendToThread` (897-1036)
- `startsNewTurn` = `freshContext` or `outputSchema`. Such a send in `steer`/`restart` mode is forced to `queue`.
- Rejects archived threads and invalid output schemas (`outputRequestProblem`).
- Steering target = `latestSteerableRun`. An explicit steer or restart with no target fails, unless a receipt exists.
- dispatchMode: `restart_active` or `steer_active{targetRunId}`; else `queue_after_active` (queue mode, or a new turn while a run is steerable); else `start_immediately`.
- `worktreeRestore.restore(thread)` before every send except `steer_active` or a missing target ("Turn start would fail on its own after the send reported success"). A failure fails the send unless a receipt exists.
- `dispatch(message.dispatch{..., deliveryIntent: "auto" for auto, explicitQueue for queue})`.
- Reads back the message, its run and the `user_message` item. A missing one (other than a queued run with no item) is `ThreadManagementDurableRunProjectionError`.
- `delivery`: `restarted` (if this command's events include a `run_interrupt_request` for a different run: the provider lacks interrupt-and-restart), `queued`, `started`, `restarted` or `steered`, from `inputIntent`.

### Other paths: what each dispatches or calls

| Path | Commands dispatched | Direct non-event calls |
|---|---|---|
| `submitRunOutput` 1038-1103 | `run.output.submit` (receipt replay with `value: null`, or validated value) | - |
| `waitForThread` 1105-1303 | - (reads and event streams) | - |
| `settleAfterRun` 1305-1444 | `thread.settle{commandId: "server:settle-after-run:<runId>:<seq>", expectedLatestRunId}` | - |
| `settleThread` 1446-1464 | `thread.settle`, or forks `settleAfterRun` when `byOwnAgent` and a run is active (returns `{settlesWhenTurnEnds: true}`) | - |
| `interruptThread` 1466-1543 | `run.interrupt`, `queued-run.cancel`, or `orchestrator.interruptRunFollowingRestart` | - |
| `forceStopThread` 1545-1724 | `run.interrupt{allowAlreadySettled}` or `thread.background-work.settle` (`"server:force-stop:<runId>:<ms>"`) | under `threadDispatch.withLock`: `agentScope.kill(threadId)`; after: `sessions.detach` (shared sessions), `sessions.releaseUnlessBusy{keepIf: laterRunActive}` |
| `stopWorkflow` 1726-1810 | - | under the thread lock: `runtime.stopTask` (15 s). Only `provider_native` + `claudeAgent` workflow subagents. Mode limit checked under the lock. |
| `awaitBackgroundTasks` 1812-1865 | - | `runtime.awaitBackgroundTasks` (15 s) |
| `stopDelegatedTasks` 1919-2017 | `thread.stop{stopDelegatedTasks: false}` per child (recursive), `delegated_task.remote.complete`/`remote.stop` | - |

Note: `submitRunOutput`, `interruptThread` and `forceStopThread` call `orchestrator.dispatch` directly in places, skipping this service's `dispatch` wrapper. **This service makes no direct event writes.**

### `waitForThread` details (1105-1303)
Takes `afterSequence` before the first read so no update is missed. Follows restart-continuation chains (`latestRestartContinuation`, `restartContinuationPending`). `untilOutput` keeps waiting while a completed run owes its output. `untilDelegatedWorkSettled` uses `delegatedTaskProgress` over runs, messages, subagents and provider threads, excluding later runs started by unrelated sends (1175-1215). It waits on streams of `run.updated`, `thread.deleted`, optionally `run.output-submitted`, `subagent.updated` and `provider-thread.updated`, plus `awaitRestartContinuation`. Timeout is `max(1, timeoutMs)`. After a timeout it re-reads, so only a run that is still active counts as timed out.

### `settleAfterRun` details (1305-1444)
Waits up to 24 h for the run. Gives up if the run didn't complete, or if a steer was read after the request. `trySettle`: an explicit `thread.unsettled{settledOverride: "active"}` after the request cancels it. A PR watch started after the request cancels it. Later non-automatic messages or runs cancel it. Later automatic runs still active mean "not yet". Otherwise dispatch `thread.settle` guarded by `expectedLatestRunId`; `OrchestratorDispatchError` and `CommandPreviouslyRejected` mean "not yet" ("A notification can start between the projection read and the guarded dispatch"). Re-evaluated on each `run.updated`, up to 24 h.

---

## 5. Settlement (ThreadSettlementService)

### State model (projection fields used)
`settledOverride` (`"settled"`, `"active"` or null), `settledAt`, `pinnedAt`, `autoSettleDisabledAt`, `snoozedUntil`, `snoozedAt`, `lastSnoozeWakeAt`, `archivedAt`, `deletedAt`, `pendingRuntimeRequest`, `pendingGuestMessageCount`, `activityRunStatus`, `pendingBackgroundTasks`, `pullRequests` (links with snapshot and watch), `linkedPullRequest`, `branchPullRequest`, `branch`, `worktreePath`, the `latest*At` fields. Manual `thread.settle`/`unsettle` and `thread.auto-settle` are Orchestrator commands; this service only issues `thread.auto-settle{commandId: "server:auto-settle:<threadId>:<uuid>", snapshotAt: thread.updatedAt, settledAt?}`.

### Candidate rules (`isAutoSettlementCandidate`, 185-200)
All of these must hold:
- not archived, `settledOverride` null, not pinned, auto-settle not disabled;
- no pending runtime request, no pending guest messages ("settling would hide the Request");
- no `activityRunStatus`;
- `backgroundWorkHoldsCompletion` false, and no PR watch task ("Settling ends a watch, which would silently drop a reviewer's later comments");
- not `threadHasQueuedTurnStart`.

### Snooze (`isSnoozed`, 203-233)
Snoozed while `snoozedUntil > now`, except:
- a pending guest message wakes the thread (the snooze stays stored);
- a pending runtime request wakes it, unless it is a `user_input` request created before the snooze;
- a `failed` thread whose run completed after the snooze (or with no snooze time) wakes it.

### Decision (`resolveAutoSettlementAt`, 235-287)
1. If any visible link has a null snapshot, do not settle.
2. If any link is open, the PR argument is ignored (only inactivity can settle). Otherwise the latest terminal link supplies the PR state.
3. Not a candidate: null.
4. A PR that settles (`pullRequestSettles`) returns settledAt = activity time. Snooze does not block this.
5. Snoozed: null.
6. `autoSettleKeepPullRequests` and the thread has any PR: null.
7. `autoSettleAfterDays` null: null.
8. Inactivity time = latest of activity, `lastSnoozeWakeAt`, and an expired `snoozedUntil`. Settles if older than `now - days * DAY_MS`.

### Sweep (`sweep`, 368-742)
- On a merge event, `pauseQuietReads` first.
- Candidates = `getSettlementCandidates(threadId?)` filtered by (`autoSettlementConfigured` or `isDelegatedAppThread`) and the candidate rule.
- Delegated app threads (subagents, linked-environment tasks) settle when not snoozed and the terminal has no active subprocess, with no PR lookup (394-408).
- Other threads: a quick decision with `pullRequest: null`. If it would settle, `keepPullRequests` is on, the thread has a branch and no visible links, defer it to the branch lookup (465-473). Otherwise settle now, re-reading settings and time and checking `terminals.hasActiveSubprocess` ("A terminal still running a program keeps its thread open"). A thread whose quick decision is null, or whose re-read decision is null, also goes on to the lookup if it qualifies.
- The rest need a lookup: threads with a branch, linked PR or branch PR and no visible links. The lookup cwd is the worktree if `<worktree>/.git` exists (an unreadable state counts as existing), else the project root. On a merge event, `git.invalidateStatus` for each cwd.
- Groups are keyed by reference or branch. Threads linked explicitly by another thread (archived included) don't settle from that PR (534-549).
- `pullRequestFor` (573-682):
  - Linked reference: a merge-event match uses the event data; a quiet open PR read within the last 5 min is assumed still open; otherwise `pullRequests.summary({recoverTransientFailure: false, bypassCache: shellClosed})`. A terminal answer is re-confirmed with `git.branchPullRequest({refresh: true})` + `repositoryIdentities.resolve({refresh: true})`, since a reused branch may now have a new open PR.
  - Branch: scheduled sweeps skip branches not selected by `noPullRequestRechecks`. Remembered git state (`confirmTerminal: false`) can rule a thread out. A terminal answer that would settle is confirmed with `freshGitState: true`.
- `not_a_repository` git errors are ignored. Group errors are logged and deferred threads are settled without a PR.
- **The branch lookup is a hosted pull request query, not a git check.** `git.branchPullRequest` (`GitManager.ts` 3929-3990, `lookupBranchPullRequest` 3757-3927) reads git for the branch's upstream ref, its remotes and the default branch (`for-each-ref`, `config`), then asks the host CLI for the branch's pull requests (`findLatestPrForHeadContext` 2575-2626, `provider.listChangeRequests`). Whether a branch is merged or closed comes from the host, never from git history alone. A repository with no remote answers null; the default branch never answers merged or closed. `confirmTerminal: false` returns a remembered terminal answer unconfirmed; otherwise a terminal answer is confirmed with a fresh git read and kept until the branch's ref or the remotes change (`settledPrLookupByBranchKey`).
- On GitHub (`GitHubSourceControlProvider.listByHead`) the query is the GraphQL document `PullRequestsByHead` (all three states, `first: 100`), sent through `gh api graphql` with its fields aliased `_0_`, `_1_`, …: the provider batches lookups that arrive within 500 ms, up to 25 per document. An owner-qualified head (`owner:branch`, used for the default branch) is a REST read instead, `repos/{o}/{n}/pulls?head=…&state=…&sort=created&direction=desc&per_page=100`. The repository comes from `git remote -v` and the `remote.*.gh-resolved` marks (`gitHubRepositoryResolution.ts`): a mark wins, then `upstream`, `github`, `origin`. Answers are cached in `prLookupCache`: 60 s for an open pull request, 5 min otherwise, and failures back off from 20 s up to 15 min. The git reads are kept for 5 min, until `invalidateStatus` bumps the checkout's epoch. talia ports this in `talia-pull-request` (`branch/`), for GitHub only, sending one document per lookup.
- Every outcome but an open pull request settles a deferred thread: a null answer, a skipped group (`undefined`) and a failed lookup all end in `settleDeferred` or `settleThread(thread, null)`.
- `noPullRequestRechecks.ts` (57 lines): a scheduled sweep looks up every branch that last had a pull request, plus at most 4 others that are due, longest unread first (ties: most recently active). A branch without one is due `clamp((now - activity) / 12, 30 min, 24 h)` after its last read. A branch is stamped when selected, so one that keeps failing cannot hold a place. Entries for branches no longer in a full sweep's groups are dropped.

### Triggers (`processEvent` 937-987, `start` 989-1028)
- `thread.settled`: `cleanUpSettledThread`, then a full sweep. `thread.archived`/`deleted`: full sweep.
- Per-thread sweep on: PR link updated or synced, issue synced, `provider-session.detached`, `run.background-work-cancelled`, `subagent.updated` (once inactive), `provider-thread.updated` (when background work no longer holds completion), `turn-item.updated` (when it can end background work; a finished `command_execution` matching a source-control `changeRequestCloseCommand` marks the thread shell-closed for a fresh read), `provider-session.updated` (not starting or running), `run.updated` (completed, interrupted, failed, cancelled, rolled_back).
- `start` forks: re-run unstarted settle scripts; a full sweep every 1 minute; a full sweep when the settings key changes; `runSweep(event)` per PR merge; `pauseQuietReads` on PR refreshes; the domain event stream.
- Comment (759-760): "A thread that just stopped must not wait behind a full sweep or another thread's host reads: clients hold it in Working only briefly, so a late settle makes it appear and then vanish." Hence the separate per-thread sweeps (8 at a time).
- `drain` = full sweeps drained + per-thread sweeps empty.

### Settle scripts (`cleanUpSettledThread` 907-935, `runSettleScript` 806-905)
- On `thread.settled`: if the thread is settled with a worktree and this `settledAt` has not run yet, `pendingSettleScripts.enqueue`. Always `terminals.closeOnSettle`. Then fork `runSettleScript`.
- `runSettleScript` runs one at a time (`Semaphore(1)`, "a script may clean up across the repository"), tracked by `pendingSettleScripts.track`:
  - After taking the slot, re-read: deleted, not settled or no worktree means dequeue.
  - A missing worktree folder means dequeue, and a warning if the project has a settle script.
  - Re-read again after the I/O: the same worktree is required, and `settledAt` is required.
  - Skip if `settleActionRunAt` already equals this `settledAt` (`thread.settled` can repeat with the same `settledAt`). This return leaves the queue entry alone: the run that started the script clears it once its command is written.
  - A child whose parent has the same worktree is dequeued ("The parent's worktree belongs to the parent").
  - `projectScripts.runForThread({trigger: "settle", observeCompletion: {}})`. Mark it run. Once the command is written, `pendingSettleScripts.settle(threadId, settledAt)`; if unwritten, clear the mark so a restart retries.
  - Wait for completion for at most 5 minutes; past that, log "settle script still running; starting the next one" (the script is not killed).
  - Errors: log and dequeue ("A failure would fail again on every start; only a shutdown leaves the script queued").
- The runner with `trigger: "settle"` (`ProjectSetupScriptRunner.ts` 494-727) differs from setup: the script is the first with `runOnSettle: true` (`settleProjectScript`); the terminal is `settle-<scriptId>-<first 8 of a UUID>`, and no earlier terminal is closed first ("Earlier settle shells may still run foreground programs"); the terminal opens with the script's `stopOnSettle` (default false); on exit 0 the terminal is closed outright, not only when idle ("Nothing closes a settle shell later"). A fenced link's thread gets `skipped-for-link`. The command wrapper, the readiness wait and the sentinel are the setup script's.

### `PendingSettleScripts` (`PendingSettleScripts.ts`, 91 lines)
- The queue is the `pending_settle_scripts` table (migration 129). The projection writes the row with the `thread.settled` event (`ProjectionStore.ts` 2860); `enqueue` upserts it again; `settle(threadId, settledAt)` deletes only the row of that settlement.
- `unstarted` is read once when the service is built, ordered by `settled_at`; `start` forks `runSettleScript` for each.
- `has(threadId)` is true while the script is queued or while a `runSettleScript` for the thread is running (`track` counts them); storage cleanup keeps the worktree while it is true.
- A script whose command was never written (`commandWritten` false) stays queued, and the service forgets that it ran, so a repeated `thread.settled` or a restart runs it again.

### Can a core-only server treat it as a no-op?
Mostly yes. It is a reactor that issues commands; no RPC calls it. Consequences:
1. Threads never auto-settle. Auto-settle is on by default: `sidebarAutoSettleOnMerge` defaults to `true` (`packages/contracts/src/settings.ts:1700`) and `sidebarAutoSettleAfterDays` defaults to `DEFAULT_SIDEBAR_AUTO_SETTLE_AFTER_DAYS`, 7 (`settings.ts:116`, `1656-1658`). `sidebarAutoSettleKeepPullRequests` defaults to `false` (`settings.ts:1697-1699`). So `autoSettlementConfigured` is normally true.
2. Terminals would not close on settle, and no settle scripts would run.
3. The Orchestrator must still accept `thread.settle`/`thread.unsettle` and project the settlement fields, because the client sends and reads them.
4. The client has its own copy of the 2-minute queued-start grace (`packages/client-runtime/src/state/threadSettled.ts:41`, `hasQueuedTurnStart` with the same clock-skew bound), so shell fields `latestUserMessageAt` and `latestRun*` (requested, started, completed) must be correct.

---

## 6. ThreadMessageIntake (`ThreadMessageIntake.ts:131-358`)

`dispatchCommand(incoming, sender{managesProviders})`:
1. `message.dispatch`: `withGuestAttachments` (guest sends use only the stored guest message's files; "A message no longer waiting gets none; the orchestrator then refuses or replays the send").
2. `queued-run.edit` from a caller without `providers:manage`: `withQueuedAttachmentsOnSignOutText`. RPC authorization already checked every other sign-out payload; this is the one case decided here.
3. `runtime-request.respond` with `attachmentsByQuestionId` (142-224):
   - `validateAttachmentLimits` (limits in AttachmentClaims, not read).
   - Claim per question (`Object.defineProperty`).
   - Read pending runtime requests. If the request's `responseCapability.type` is `"message"`, the answers stay as they are; otherwise `appendUserInputAttachmentPaths` adds file paths to the answer text.
   - On preparation error, release claims.
   - After dispatch, release unused claims only if a `turn-item.updated` `user_input_request` with this request id is in the stored events. "Replayed receipts refer to the first answer … missing resolution leaves delivery ambiguous."
   - On a not-accepted error, release all.
4. Any command other than `message.dispatch`, or a `queued-run.edit` with `attachments`, dispatches directly.
5. `queued-run.edit` with attachments and no receipt: every non-pending-upload attachment must exist on disk, else "attachment not found" ("A stale view can keep a file that another client's edit dropped and deleted").
6. `claimPendingAttachments`, then `remapComposerContextAttachments(context, original, claimed)`, then dispatch. Release unused claims against `message.updated` attachments. On a `dispatchWasNotAccepted` error, release all.

`launchThread` (298-358): validate limits. Without pending uploads, launch directly. Uploads require `threadId`. Claim, remap context, launch, release unused against `projection.messages[].attachments`. On error, release if `ProviderInstanceDisabledError`, or if the operation is `resolve-project`/`read-receipt`, or if `create-thread`/`dispatch-message` failed with a known pre-commit cause. A projection error under `create-thread` doesn't count: "Projection errors under create-thread can occur after the message commit."

`dispatchWasNotAccepted` tags: `OrchestratorCommandRejectedError`, `ThreadAlreadyExistsError`, `ProjectionError`, `ProviderAdapterError`, `CommandPreviouslyRejectedError`, `CommandIdConflictError`, `SubagentThreadReadOnlyError`, `ThreadMovedError`, `ThreadAboveModeLimitError`, `ProviderSelectionBusyError`, `RuntimeModeAboveCeilingError`, `ThreadManagementProviderInstanceDisabledError`, `ThreadManagementWorktreeRestoreError`.

---

## 7. Timers, timeouts, limits, thresholds

| Value | Where | Purpose |
|---|---|---|
| 20 s | `ThreadLaunchService.ts:77` | Timeout for LLM branch-name generation ("a rate-limited provider would hold it for minutes") |
| 1,000 ms | `ThreadLaunchService.ts:902` | Submodule clone-progress update throttle |
| exponential 1 s, cap 30 s, unbounded | `ThreadLaunchService.ts:1410-1416` | Retry of the `prepared-run.fail` write while the run is `preparing` |
| 1 minute | `ThreadSettlementService.ts:1007` | Full settlement sweep interval |
| 5 minutes | `ThreadSettlementService.ts:60` | Max wait holding the settle-script slot |
| 24 h (`DAY_MS`) | `ThreadSettlementService.ts:59` | Multiplier for `autoSettleAfterDays` |
| 8 | `ThreadSettlementService.ts:476, 505, 511, 739, 773` | Sweep, lookup and invalidation concurrency; per-thread sweep slots |
| 1 | `ThreadSettlementService.ts:802` | Settle scripts run serially |
| 30 min | `QUIET_AFTER_MS` (`PullRequestSyncReactor.ts:51`) | Open PR with no update this long counts as quiet |
| 5 min | `QUIET_SYNC_INTERVAL_MS` (`PullRequestSyncReactor.ts:52`) | Quiet PR re-read cadence; also the pause after a merge or refresh |
| about 1 minute | comment, `ThreadSettlementService.ts:343-344` | Branch lookup caches an open PR (cache itself not read) |
| 2 min | `QUEUED_TURN_START_GRACE_MS` (`Orchestrator.ts:857`) | Queued-turn-start window; absolute value bounds clock skew |
| 24 h | `ThreadManagementService.ts:631` | `settleAfterRun` wait for the run and for settling |
| 10 s | `ThreadManagementService.ts:633` | Force-stop wait for session release before reporting `releasing` |
| 15 s | `ThreadManagementService.ts:1798, 1847` | `stopTask` and `awaitBackgroundTasks` timeouts ("cannot hold the thread lock") |
| 2 permits | `ThreadManagementService.ts:742` | Concurrent transcript exports ("can otherwise hold every SQLite reader") |
| 50 MiB | `PROVIDER_SEND_TURN_MAX_FILE_BYTES` (`packages/contracts/src/chatAttachment.ts:17`) | Transcript export size limit |
| `max(1, timeoutMs)` | `ThreadManagementService.ts:1295` | Caller-supplied wait timeout |
| 120,000 chars | `PROVIDER_SEND_TURN_MAX_INPUT_CHARS` (`chatAttachment.ts:13`), `ProviderTurnStartService.ts:921-923` | Prompt length after quote expansion |
| 16,000 tokens | `DEFAULT_HANDOFF_TOKEN_CAP` (`packages/provider-core/src/server/handoffBudget.ts:15`), `ProviderTurnStartService.ts:1506-1508` | Default handoff budget cap (overridable by `handoffTokenCapConfig`) |
| `rowLimit: 1` | `ThreadMessageIntake.ts:79` | Guest-message snapshot read |

---

## 8. Entanglement and traps

### Optional features interleaved into core flows
- **Turn start**:
  - Forks: native fork transfer, fork-history handoffs, rewound fork (701-841, 1880-2085). Omit by treating `nativeForkTransfer` as undefined.
  - Side chats (815-879, 2647-2660, 2724-2741). Omit with `sideChatHandoff` undefined.
  - Subagents and delegation: subagent-result transfers, stopped delegated task notes, routable subagents (703-706, 1482-1497, 2592, 2899-2904).
  - v1 import (2173-2182); Codex `invalid_encrypted_content` (2105-2152); goals (1451-1455); output schemas (1457-1460); provider sign-out and compaction slash commands (946-1046, 1294-1337); manual resume (880-889, 2380-2395).
  - **Cannot be cleanly dropped**: abandoned-turn repair, cut-turn settlement, and resume-failure recovery to a fresh native session with a full summary. Those depend on the handoff machinery (`deliverContextHandoffs`, budgets, `ContextHandoffService.prepareProviderHandoff`), so a core port needs a minimal version of it.
- **Launch**: task folders and multi-repo, Scratch and managed folders, `linkOrigin`, `delegatedFrom`, `workflowRun`, agent permissions (`projectCommandsFor`, `DispatchModeLimit`), imported native threads. Core needs root and single-repo worktree paths only. Note that `managedFolders.folderForThread` can turn a root launch into `existing_worktree`.
- **ThreadManagementService**: most of it (delegated tasks, workflows, force stop, background waits, output submission) is optional. Core needs `dispatch`, `sendToThread`, `interruptThread`, reads, and possibly `waitForThread`.
- **Settlement**: PR logic dominates. Delegated-thread settlement is a separate branch.

### Comments describing past bugs
- "Pass the stored provider row for adoption; adapter-minted duplicates make activeProviderThreadId flap." (`ProviderTurnStartService.ts:2087`)
- The provider returned its existing session when asked for a fresh one (`ProviderTurnStartService.ts:2313-2336`); now never retried and the load is forgotten first.
- "The native resume RPC can succeed while persisted input still rejects every turn." (`ProviderTurnStartService.ts:2143`)
- "Until a replacement starts, a retry must not resume or prompt the abandoned native session, even when opening the replacement fails (an initialize timeout)." (`ProviderTurnStartService.ts:2267-2268`)
- "A cancel must see the renamed branch, or its cleanup deletes the old name." (`ThreadLaunchService.ts:1054`)
- "A full disk rejects this write as well … hold the thread's queue until a restart." (`ThreadLaunchService.ts:1396-1398`)
- "Tasks saved before the base followed the repo's default branch kept 'main', and a base branch can be deleted after it was recorded." (`ThreadLaunchService.ts:579-584`)
- "A worktree folder can outlive its .git, and git there fails with not_a_repository." (`ThreadSettlementService.ts:493-494`)
- "A shell merge or close sends no event"; "Azure's updatedAt never moves while open"; "one `az` per read on Azure DevOps". (`ThreadSettlementService.ts:343-356`)
- "a late settle makes it appear and then vanish." (`ThreadSettlementService.ts:759-760`)
- "Older versions also stored subagent replies as history handoffs." (`ProviderTurnStartService.ts:701-702`)

### Ordering requirements
- Hold the workspace **before** forking preparation (`ThreadLaunchService.ts:1446`).
- `launch` is uninterruptible between committing the message and scheduling preparation (1805-1807).
- Workspace metadata is written uninterruptibly before release; release and dispatch are uninterruptible together (1014, 1232-1245).
- Join the branch rename before releasing the run (1229).
- Turn start: record inline handoffs before `startTurn`, serialized with dropped-prompt restoration under `inlineDeliveryLock` (`ProviderTurnStartService.ts:2652, 2717-2755, 2923-2929`).
- Mark the provider thread `error` before opening a replacement (2269-2289).
- The recovery turn item is shown only with the running write (2489).
- Hold the workspace lease only during startup; worktree setup runs outside it and re-enters (1072, 2958).
- Await the baseline before returning `CUT_TURN_SETTLED` (1422-1423).
- Recovery summary ordering: earlier pending handoffs, then the summary, then this run's handoffs (1773-1780).
- Settlement: `fullSweepPending` is cleared at the start of a sweep so events during it can request one follow-up (762-763).

### Races explicitly guarded
- Every `eventSink.writeIfRunCurrent` (active attempt + expected status). Uncommitted means return quietly.
- `isCurrentAttemptInStatus("starting")` re-checks after each long await (1164, 1291, 1952, 2241, 2357), and `"running"` inside the start (2645, 2782).
- `expectedBranch`/`expectedWorktreePath`/`expectedEmpty` on metadata updates (`ThreadLaunchService.ts:1072-1073, 1099-1100, 1327, 1613`).
- `expectedLatestRunId` on settle-after-run (`ThreadManagementService.ts:1420`).
- `forceStopThread` checks and kills under the thread lock. `releaseUnlessBusy` re-checks atomically with turn starts, and `keepIf` catches a promoted follow-up that hasn't marked its turn busy.
- `process/agentScope.ts:405–436` only kills active, non-shared tracked scopes. It writes `1` to the scope's `cgroup.kill` first and falls back to `systemctl --user kill --signal=SIGKILL`. A successful kill wins over the shared or releasing outcomes, but settlement and session teardown still run.
- Event-sequence snapshots taken before reads so subscriptions replay (`ThreadManagementService.ts:1114-1118`; `ThreadLaunchService.ts:1459`).
- Settle scripts re-read the thread after taking the slot and again after worktree I/O.
- The `reservePreparation` set prevents scheduling the same command's preparation twice.
- Receipt checks make retries replay (`hasReceipt` throughout; enablement skipped with a receipt).

---

## Coverage

Read in full, in consecutive chunks with no gaps:
- `apps/server/src/orchestration-v2/ThreadMessageIntake.ts` lines 1-358
- `apps/server/src/orchestration-v2/ThreadSettlementService.ts` lines 1-1034
- `apps/server/src/orchestration-v2/ThreadLaunchService.ts` lines 1-1949
- `apps/server/src/orchestration-v2/ThreadManagementService.ts` lines 1-2196
- `apps/server/src/orchestration-v2/ProviderTurnStartService.ts` lines 1-3077

Outside these files, read only:
- the constant definitions found by grep: `QUEUED_TURN_START_GRACE_MS` (`apps/server/src/orchestration-v2/Orchestrator.ts:857`, `packages/client-runtime/src/state/threadSettled.ts:41`), `QUIET_AFTER_MS`/`QUIET_SYNC_INTERVAL_MS` (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:51-52`), `PROVIDER_SEND_TURN_MAX_INPUT_CHARS`/`PROVIDER_SEND_TURN_MAX_FILE_BYTES` (`packages/contracts/src/chatAttachment.ts:13, 17`), `DEFAULT_HANDOFF_TOKEN_CAP` (`packages/provider-core/src/server/handoffBudget.ts:15`);
- `packages/client-runtime/src/state/threadSettled.ts` lines 1-80;
- `packages/contracts/src/settings.ts` lines 1654-1662 and the grep hits at 1373-1374, 1413-1414, 1451, 1700, 2368-2372.

Not read: RunExecutionService, Orchestrator (beyond line 857), EventSink, AttachmentClaims, ContextHandoffService, ContextHandoffDelivery, ProviderSessionManager, RuntimePolicy, `workspaceLease.ts`, `restoreMissingWorktree.ts`, WorktreeSetupTracker, TaskFolders, PendingSettleScripts, `noPullRequestRechecks.ts`, and `packages/provider-core/src/server/ProviderAdapter.ts`. Anything above about their behaviour is inferred from call sites and comments in the five files.
