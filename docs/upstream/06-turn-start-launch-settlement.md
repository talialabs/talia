> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's; `~` marks an approximate or changed range.

# Turn start, thread launch, thread management, settlement, message intake
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; corrected against `e6cb4d2b65` on 2026-12-21 (from the diffs of the five files; unchanged passages were not reread)
- Scope: apps/server/src/orchestration-v2/ProviderTurnStartService.ts, ThreadLaunchService.ts, ThreadManagementService.ts, ThreadSettlementService.ts, ThreadMessageIntake.ts, all read in full
- Pass: second pass

All paths are relative to the upstream repo root. Unless a path is given, a file name such as
`ProviderTurnStartService.ts` means `apps/server/src/orchestration-v2/<file>`. Line references
(`file:line`) point at that commit.

## Changed since 5c94125b

**Turn start.**
- The entry loops: `start` may ask to run again for a checkout outside the leased paths (`retryCheckout`), a lost launch admission (`RETRY_ADMISSION`), worktree setup, or (up to twice) `CUT_TURN_SETTLED`. A deleted thread returns quietly.
- A thread without a worktree now leases every repository root its project folders and runtime policy reach, not only the project root.
- The baseline is **not** captured again when `run.startedAt` is set (a restarted run), and it runs under `providerSessions.holdForTurnStart`.
- `providerTurnOrdinal` comes from `nextProviderTurnOrdinal`; run execution also gets `readLatestProviderTurnOrdinal`.
- Prompt: after a `steering_restart` on a session with restart-steer receipts, unread steers are sent again ahead of the message (`restartSteerPrompt.ts`; `message.carriedSteerMessageIds`). Agent messages may be replaced by a short reference (`withMessageReferences`). The restart note became `turnContext`: a server-failure note, stopped PR watches, the last answer of a scheduled run that used another session, then the restart notes.
- Side-chat handoffs are sent again to any fresh native session (rewind, resume recovery, provider switch), and files of an unanswered request follow a provider switch.
- A rewound session that nothing has prompted yet is resumed and given the recovery handoff instead of being replaced. No handoff is made when there is nothing to carry.
- New settle case: `/compact` on a removed worktree fails. A background-prepared compaction can be applied at turn start. Delegated agent runs can wait for a launch slot (`DelegateLaunches`).

**Launch.**
- A new-worktree request may come without `baseRef`; `resolveClientWorkspaceStrategy` supplies it for a plain project (`plainProjectBaseRef`, else `HEAD`) and otherwise fails with `ThreadLaunchBaseRefRequiredError`.
- `custom` branch naming formats the temporary name as `static` does.
- A retried launch with no message whose worktree was never bound prepares it again, with command id `<commandId>:resume:<uuid>`.
- A failed preparation with no run marks the workspace failed, so the next message does not start in it.
- After a setup script the provider registry rescans the worktree.
- New inputs: `group`, `reviewPullRequest`, `linkedSender`, `projectCheckStartedAt`; new operation `verify-thread`.

**Thread management and intake.**
- A compaction message needs no worktree restore. A `steered` result says whether the provider has `read` it.
- `waitForThread` can return on start (`untilStarted`) or on a new pending question (`questionCursor`), and follows a queued message moved into another run by Send now.
- `settleAfterRun` uses `orchestrator.settleThreadIfUnchanged`.
- Command output still running is merged into items on read (`CommandOutputHub.withLiveOutput`).
- Intake: `OrchestratorSteerBlockedByQuestionError` counts as not accepted; a failed attachment claim with an existing receipt replays the dispatch.

**Settlement.** A scheduled run that said nothing settles at once; only pull requests the thread owns (created, manual, review target or its branch) settle it; an active snoozed override can settle; a settle script waits until the last open thread leaves the worktree. Not used by a plain conversation otherwise.

## Corrections to the first pass

The first pass assumed some things these files do not do:

- **ThreadLaunchService does no title generation.** The launch only passes `titleSeed: input.title`
  on the initial message when `generateTitle` is true (`ThreadLaunchService.ts:~1750`). Whatever
  generates the title runs elsewhere.
- **ThreadManagementService has no archive or delete paths** and cleans up no worktrees, sessions
  or attachments. Its `dispatch` adds only legacy-transcript loading and a provider-instance
  enabled check (`ThreadManagementService.ts:~925-937`). Worktree removal on cancelled or failed
  launches lives in ThreadLaunchService (`ThreadLaunchService.ts:~1310-1411`).
- **ProviderTurnStartService builds no system prompt.** It assembles the user prompt text (sender
  note, composer context, output-schema instructions, restart note, inline history and side-chat
  summary) and resolves a runtime policy. It does not build system prompt sections. `startTurn`
  itself is called from RunExecutionService, which this pass did not read.
- "10 sites that write events directly" held at `5c94125b`; at the pin there are 11 in ProviderTurnStartService.
  Two of them are **not** guarded (#5 and #9 below). ThreadLaunchService has one more unguarded
  direct write (`recordBranchRenameFailure`, `ThreadLaunchService.ts:426-464`).

---

## 1. Structural map

### ThreadMessageIntake.ts (418 lines)

| Lines | Function | What it does |
|---|---|---|
| 26-48 | `dispatchWasNotAccepted` | Lists the error tags known to come before `commitCommand`. Only these release claimed attachments; any other dispatch error may come after a commit. |
| 49-50 | `isOrchestratorError`, `isThreadManagementError` | Schema guards. |
| 52-70 | `releaseUnusedClaims` | Releases claimed paths except those of accepted attachments (and their `${path}.txt` sibling). |
| 77-105 | `withGuestAttachments` | For `message.dispatch` with `guestMessageId`, replaces the attachments with those of the matching pending guest message (or `[]`). Reads the thread snapshot window with `rowLimit: 1`. |
| 112-136 | `withQueuedAttachmentsOnSignOutText` | For a `queued-run.edit` whose text is a provider sign-out prompt and has no `attachments`, coming from a caller without `providers:manage`. A receipt replays. Otherwise it reads the queued run's message attachments. None means an authorization error; some means it carries them on the edit. |
| 143-307 | `dispatchCommand` | The intake path (section 6). |
| 318-331 | `sendToThread` | Claims pending attachments, then `ThreadManagementService.sendToThread`; releases claims afterwards. |
| 309-316, 333-356 | `AttachmentSendConflictError`, `makeAttachmentSender` | Send with attachments under a per-command-id lock; a retry of an accepted `retryable` send returns the run it made. |
| 358-418 | `launchThread` | Validates attachment limits, claims uploads (requires `threadId`), then `ThreadLaunchService.launch`; releases claims afterwards. |

### ThreadSettlementService.ts (1,197 lines)

| Lines | Function | What it does |
|---|---|---|
| 61-62 | constants | `DAY_MS`, `SETTLE_SCRIPT_SLOT_TIMEOUT = "5 minutes"`. |
| 64-86 | `toMillis`, `latestMillis`, `threadActivityAtMs` | Activity time = latest of the latest user message, run requested, run started and run completed; else `createdAt`. |
| 88-100 | `pullRequestMatchesProject` | Compares canonical repository keys. |
| 102-114 | `branchPullRequestKey` | Key from a PR URL, else from `repositoryKey` + number. |
| 121-126 | `linkTerminalAtMs` | Merged or closed time, else -Infinity. |
| 129-137 | `settlementPullRequestLinks` | Visible links, excluding links added after the PR already merged or closed. |
| 178-200 | `threadHasQueuedTurnStart` | True if the latest user message is within `QUEUED_TURN_START_GRACE_MS` (absolute age, which bounds skew both ways) and no run was requested, started or completed after it. False if status is `failed`. |
| 202-224 | `pullRequestSettles` | A closed PR (or a merged one with `autoSettleOnMerge`) settles if its terminal time is at or after max(createdAt, latestResumingMessageAt). |
| 226-247 | `isAutoSettlementCandidate` | Candidate rules (section 5). |
| 249, 256-272 | `isSnoozed` | `isSnoozed` is now `ProjectionStore.isSnoozed`; `worktreeUsedByOtherThread` says whether a settle script must wait. |
| 274-317 | `resolveAutoSettlementAt` | Returns the settledAt timestamp or null. |
| 319-325 | `ThreadSettlementServiceV2` | Service tag: `start`, `drain`. |
| 327-336 | `autoSettlementConfigured` | Any global or per-project auto-settle setting is on. |
| 338-360 | `autoSettlementSettingsKey` | Stable JSON key used to detect settings changes. |
| 362-1197 | `make` | Contains everything below. |
| 375-400 | state | `shellClosedThreads`, `quietOpenReadAt`, `quietPausedAtMs`, `pauseQuietReads`. |
| 405-795 | `sweep(mergedPullRequest, threadId?)` | One settlement sweep. |
| 434-489 | `settleThread` (inside `sweep`) | Per-thread decision, then dispatches `thread.auto-settle`. |
| 605-624 | `wouldSettle` | Whether any thread in a group would settle with a given PR state. |
| 626-735 | `pullRequestFor` | PR lookup per group (linked reference, or branch lookup through git). |
| 738-752 | `scheduledLookups` | Rate-limits scheduled branch lookups through `noPullRequestRechecks`. |
| 797-811 | `runSweep` | Runs `sweep` with `BackgroundGitWork`; logs failures. |
| 812-825 | full-sweep worker | A drainable worker plus a `fullSweepPending` flag (at most one follow-up). |
| 830-851 | `sweepThread`, `enqueueThread` | Per-thread sweeps, 8 at a time, states queued, running or rerun. |
| 865-1049 | `runSettleScript` | Runs a settle script (section 5). |
| 1051-1077 | `cleanUpSettledThread` | Queues the settle script, closes terminals, runs the script. |
| 1091-1150 | `processEvent` | Maps domain events to sweeps. |
| 1152-1191 | `start` | Forks the background loops. |

### ThreadLaunchService.ts (2,098 lines)

| Lines | Function | What it does |
|---|---|---|
| 82 | `BRANCH_NAME_TIMEOUT = "20 seconds"` | |
| 84-98 | `ThreadLaunchWorkspaceStrategy` | One of `root{branch?}`, `existing_worktree{worktreePath, branch?}`, or `worktree{baseRef, branch?, startFromOrigin?, repositories?}`. |
| 100-147 | `ThreadLaunchInitialMessage`, `ThreadLaunchInput` | Includes `reuseExistingThread`, `generateTitle`, `titleRenamed`, `importedNativeThread`, `linkOrigin`, `delegatedFrom`, `workflowRun`, and `outputSchema` on the message. |
| 149-175 | `PreparationInput`, `ThreadLaunchPreparationInput`, `ThreadLaunchResult` | |
| 177-280 | errors | `ThreadLaunchError` (operations: resolve-project, read-receipt, generate-metadata, provision-worktree, run-setup-script, create-thread, update-thread, dispatch-message, release-run, fail-run), `BaseRefError`, `BranchExistsError`, `BranchConflictError`, `NotRepositoryError`, `RepositoryUnusableError`. |
| 282-336 | service shape | `launch`, `checkWorktreeBase`, `isNonGitProject`, `childWorktreeRepositories`, `resolveClientWorkspaceStrategy`, `retryPreparation`, `prepareRun`. |
| 340-347 | `failureDetail` | "Workspace preparation failed during …" message. |
| 370-373 | `launchBranch` | A root launch with no branch uses `git.currentBranch`. |
| 374-375 | `preparationScope`, `scheduledLaunches` | Scope for background preparation; an in-memory set of command ids. |
| 390 | `maxRuntimeMode` | The managed-policy limit, fixed for the server's life. |
| 397-415 | `projectCommandsFor` | Whether project code (setup scripts, task-folder commands) may run. Re-evaluated before each piece of project code. |
| 418-424 | `askedByAgent` | An agent asked for this run if the message (else the thread) was created by `agent`. |
| 426-464 | `recordBranchRenameFailure` | Direct `eventSink.write` of a `system_notice` turn item, with no guard. |
| 466-469 | `readReceipt` | |
| 474-496 | `validateReusableThread` | A reused thread must be in the same project, not archived or deleted, with no messages and no runs. |
| 498-609 | `checkWorktreeBase` | Pre-flight checks for a worktree launch (missing repository, then base ref, then branch exists or conflicts). |
| 611-623 | `isNonGitProject` | `checkpointStore.isGitRepository` is false. |
| 631-672 | `worktreeFallbackBase` | Falls back to the remote default branch (fetched), then the tracking ref (only if the fetch failed), then the current branch, then HEAD. |
| 674-687 | `worktreeIsShared` | Another thread (archived included) has a worktree path under this root. Compared by real path. |
| 689-1412 | `prepareInBackground` | The workspace pipeline. |
| 1414-1491 | `failPreparedRun` | Dispatches `prepared-run.fail`, retrying on storage failure. |
| 1493-1506 | `reservePreparation`, `releasePreparation` | |
| 1508-1565 | `schedulePreparation` | Holds the workspace, forks preparation, and races it against interrupt events. |
| 1567-1917 | `launch` | |
| 1919-1943 | `prepareRun` | |
| 1945-1972 | `retryPreparation` | |
| 1974-2022 | `scheduleRunPreparation` | |
| 2024-2058 | `resolveClientWorkspaceStrategy` | A person's worktree request in a non-git project folder with no task plan becomes `root`. |
| 2060-2085 | `childWorktreeRepositories` | Repositories of the parent's task folder; fails if none is left. |

### ThreadManagementService.ts (2,514 lines)

| Lines | Function | What it does |
|---|---|---|
| 95 | `ThreadManagementSendMode` | `auto`, `queue`, `steer` or `restart`. |
| 102-128 | `withCreationProvenance` | Removes `linkOrigin`, `delegatedFrom`, `initialMessage` and `workflowRun` from a client's `thread.create` (only the server may set them) and stamps `createdBy`/`creationSource` on create, message, fork, merge-back and delegated-request commands. |
| 130-165 | `existingThreadIdsForCommand` | Threads whose legacy transcript must be loaded first. `thread.create`, `thread.visit` and `thread.mark-unread` load none. |
| 254-446 | errors | Includes `ThreadManagementProviderInstanceDisabledError` and `ThreadManagementWorktreeRestoreError`. |
| 448-633 | `ThreadManagementServiceShape` | |
| 640-690 | `ACTIVE_RUN_STATUSES` (`preparing`, `starting`, `running`, `waiting`), `isActiveRun`, `isTerminalRunStatus`, `latestRun`, `latestActiveRun`, `latestSteerableRun` | A run is steerable when it is `running`, has an active attempt, and that attempt's provider turn is `running`. |
| 692-694 | constants | `SETTLE_AFTER_RUN_WAIT_MS` = 24 h, `FORCE_STOP_REASON`, `FORCE_STOP_RELEASE_WAIT = "10 seconds"`. |
| 716-735 | `assertProviderInstanceEnabled` | Skipped if a receipt exists; otherwise checks `resolveProjectProviderInstanceEnabled`. |
| 737-756 | `isProviderInstanceEnabledForProject`, `hasReceipt` | |
| 758-819 | legacy transcript wrappers | `ensureLegacyTranscript`, `ensureProjectionTranscript`, `ensureCommandTranscripts`, `getThreadProjection`, `getCheckpointContext`, `getThreadSnapshot`. |
| 822-857 | `getThreadTranscript` | Limited to 2 concurrent exports; size checked against `PROVIDER_SEND_TURN_MAX_FILE_BYTES`. |
| 870-923 | `assertDispatchTargetEnabled` | |
| 925-937 | `dispatch` | `ensureCommandTranscripts`, then `assertDispatchTargetEnabled`, then `orchestrator.dispatch`. |
| 939-963 | `getProjectThreadRecords` | Fails with not-found if the project differs or the thread is deleted. |
| 965-989 | `listProjectThreads` | Hides side chats; without subagents, hides unlisted lineages and delegated app threads. |
| 991-1156 | `sendToThread` | |
| 1158-1192 | `steerQueuedRun` | "Send now" for a scheduled task's queued run; false leaves it queued. |
| 1194-1259 | `submitRunOutput` | |
| 1261-1565 | `waitForThread` | |
| 1567-1709 | `settleAfterRun` | |
| 1711-1729 | `settleThread` | |
| 1731-1808 | `interruptThread` | |
| 1810-2003 | `forceStopThread` | |
| 2005-2089 | `stopWorkflow` | |
| 2091-2157 | `awaitBackgroundTasks` | |
| 2160-2209 | `childNeedsStop` | Mirrors what `thread.stop` would change. |
| 2211-2309 | `stopDelegatedTasks` | Recursive over child threads. |
| 2312-2445 | service object | Many plain pass-through reads, most wrapped in `ensureProjectionTranscript`. |
| 2449-2476 | `layerThreadWorktreeRestoreNoop` | |
| 2478-2488 | `layerLegacyV1ThreadImporterNoop` | |
| 2490-2514 | `layer` (with both no-op layers), `layerWithLegacyImporter` | |

### ProviderTurnStartService.ts (3,851 lines)

| Lines | Function | What it does |
|---|---|---|
| 128-145 | `ProviderTurnStartError`, `WorktreeSetupScriptFailedError` | |
| 148-153 | `NON_COMPLETING_TERMINAL_RUN_STATUSES` | `failed`, `interrupted`, `cancelled`, `rolled_back`. |
| 155-185 | `abandonedProviderTurns` | Provider turns still `running` that belong to an earlier non-completing run (any of its attempts) on the same provider thread. |
| 191-213 | `nextProviderTurnOrdinal` | Highest stored ordinal + 1, plus one for every started attempt after the newest one with a stored turn (it may still store one). |
| 219-254 | `findBaselineSourceOrdinal` | The earlier run whose ready end checkpoint is still the baseline, used when every run since is a queued message promoted into it as a steer. |
| 256-257 | `CUT_TURN_SETTLED` | |
| 264-299 | `unsettledStoppedProviderTurn` | The latest delivered cancelled or interrupted provider turn on this native thread whose kept or dropped state is unknown. |
| 314-328 | `PROMPT_REFUSAL_TAGS`, `refusedBeforePrompt` | Claude errors meaning the prompt was never read. Also `ProviderAdapterTurnStartError.refusedBeforePrompt`, and Claude "query ended before turn". |
| 331-335 | `outcomeUnknown` | `CodexAppServerUnresponsiveError`: the provider may have acted, so never retry. |
| 339-356 | `nativeSessionLoadFailed` | ACP `session/load` or `session/resume` request errors, or lost ACP connections. |
| 363-405 | `nativeSessionMissesKeptTurns` | Whether a provider that cannot truncate (roll back its conversation) lost the conversation kept before this run. |
| 408-417 | `ProviderTurnStartRunStateMissingError` | |
| 419-434 | constants | `RESUME_PROMPT = "Continue where you left off."`, `START_GAVE_UP_MESSAGE`, `startFailureMessage`. |
| 436-450 | shape | `start({threadId, runId, willRetry?})`, `failStartingRun({threadId, runId, attemptId, rootNodeId, message?})`. |
| 511-609 | `makeRunControls` | Callbacks passed to run execution: `isCurrentAttemptInStatus`, `shouldStartProviderTurn` (the attempt is `running`), `shouldFinalizeRun` (`starting` or `running`), `hasUnpairedRunInterruptRequest`, `hasWorkspaceMoved`, `loadUnsettledWork`, `loadRunInterruptReason`, `loadInheritedBackgroundTurnItems`. |
| 611-660 | `makeDeliverySession` | Wraps the session so its first `startTurn`/`resumeTurn`/`compactThread` goes through `startWithHandoffs`, and later ones go straight to the session. |
| 662-770 | `writeBeforeStart` (was `settleRunBeforeStart`) | Ends a run before any provider turn, or with status `starting` writes only the item and provider thread (direct write #1). Takes `beforeWrite` and `additionalEvents`; returns `settled`, `switched`, `stopped` or `unused`. |
| 776-955 | `applyPreparedCompaction` | Moves the provider thread onto a compaction prepared in the background (step 14b). |
| 957-3639 | `start` | The turn start (section 2). |
| 3667-3802 | `startWithWorkspaceLease` | The public `start`. |
| 3805-3851 | `failStartingRun` | |

---

## 2. Turn start (ProviderTurnStartService)

### Entry: `startWithWorkspaceLease` (`ProviderTurnStartService.ts:~3667-3802`)

1. Reads the thread. A delegated app thread started with a launch slot, whose run is `starting` and was asked by an agent, first acquires admission (`launches.acquire`). The working directory is `thread.worktreePath`, else the project's `workspaceRoot` (`includeDeleted: true`); without a worktree, `sharedCheckoutRoots` collects the repository roots of every project folder and policy path.
2. `startSettled` = `start(input)`, run again up to twice while it returns `CUT_TURN_SETTLED` (a cut turn was settled, or the thread moved to a compacted session).
3. Wraps it in `withTurnStartReservation(fs, path, resolve(cwd), …)` around `withTurnStartLeases(shared roots, else [cwd])`. Storage cleanup removes worktrees under the same lease. Only startup holds it; the provider turn runs after it is released.
4. A loop then handles the other answers: `RETRY_ADMISSION` waits (`admission.retry`); `{retryCheckout}` leases again with the extra policy paths; `{worktreeSetup}` runs setup outside the lease and stops if it failed. Then the returned run-execution effect runs, and any non-interrupt failure after the running write is only logged ("Run execution failed after starting"). Run execution owns finalization from then on, so a later failure must not settle a replacement attempt that steering committed.
5. Non-interrupt failures before that become `ProviderTurnStartError{runId, cause, attemptId?, rootNodeId?}`, using the captured starting run.

### `start` in 19 steps (plus 6b and 14b) (`ProviderTurnStartService.ts:~957-3639`)

1. **Load and check** (957-1000). `projectionStore.getTurnStartContext(threadId, runId)`. A missing run is an error. Status other than `starting` returns quietly. `captureStartingRun(run)`. A deleted thread returns quietly too. With shared checkout paths, the runtime policy is resolved here, before any write; a folder outside them returns `{retryCheckout}`.
2. **Gather records** (1000-1180). Root node, active attempt, provider thread, user message, checkpoint scope. Subagent-result transfers are excluded from history (older versions stored subagent replies as handoffs, 701-706). Fork transfers into this thread. `contextBoundaryOrdinal`. Rewind-boundary handoff detection (`findProviderHandoffAtRewindBoundary`, `rewoundHandoff`, `deferredRewoundHandoff`; slash commands defer inline delivery). `isPendingForRun` (786-814) selects `ready` handoffs: those targeting this run, or targeting earlier failed, interrupted or cancelled runs on the same provider thread (unless already injected or inline from known provider threads), or completed slash-command runs with no delivery. Side-chat handoffs are split out (815-833). `nativeForkTransfer` = a pending, unresolved fork transfer for this run (834-841). Missing root node, attempt, provider thread, `providerSessionId`, message or checkpoint scope fails with "missing its execution projection state" (842-854).
3. **Retire carried side-chat handoffs** when the run is fresh-context and not a scheduled fresh run: write them as `superseded` (1155-1182). Direct write #2. An uncommitted write returns. The test is now any ready side-chat handoff (`activeSideChatHandoffs`), delivered or not, and all of them are superseded.
4. **Manual resume** (~1185). `manualResume` = `manualContinuationOfRunId` is set and the attempt reason is not `steering_restart`. `unsentManualContinuationSource` may give an earlier unsent message. `providerMessage` = that message, else the run's own.
5. **Length limit** (1225-1260). If `expandAssistantCitationsForProvider(text).length > PROVIDER_SEND_TURN_MAX_INPUT_CHARS` (120,000), settle `failed` with "Message is too long" (signal `expanded-input-too-long`).
6. **Slash commands with no attachments** (1262-1345). `/compact` with no conversation is an empty compaction. Otherwise `providerAuth.tryHandlePromptCommand` runs against the last native thread's provider instance ("account commands still target the last native session", 952). `sentByPerson` = created by `user` and not scheduled. An empty compaction, an auth failure or a handled sign-out settles the run before start: failed with an error item, or completed with a `command_execution` item "Provider signed out". The provider thread status is reset to `idle`/`not_loaded`, or kept at `error`. These writes are `writeBeforeStart`.
6b. **Compaction on a removed worktree** (1346-1390). An explicit (not idle) `/compact` whose worktree was removed (`findRemovedWorktree`) settles `failed` with "Cannot compact without the thread's worktree" (signal `removed-worktree-compaction`).
7. **Worktree restore** (1391-1470). `restoreMissingWorktree(thread)`. On failure: if `willRetry`, propagate. Otherwise settle with signal `worktree-recreate-failure`; if the folder is still missing, use code `WORKSPACE_MISSING_ERROR_CODE`. If a folder was recreated or setup is still pending (`markSetupPending`/`pendingSetup`), return `{worktreeSetup}`. That runs `worktreeRestore.runSetupOnce(path, setupScripts.runForThread(...))`. An async script is detached. A synchronous non-zero exit raises `WorktreeSetupScriptFailedError`. Then `setupDone`. Setup failure settles with `worktree-setup-failure`; success re-enters `startWithWorkspaceLease`. Comment (1072): "Opening the setup terminal takes its own workspace lease." The provider registry rescans the worktree around the setup script.
8. **Inherited background items** (1473-1495). `getInheritedBackgroundTurnItems`. Failure propagates if `willRetry`, else settles with `runtime-recovery-read-failure`. Builds `runControls`.
9. **Runtime policy** (1499-1520). `runtimePolicy.resolve({thread, modelSelection})`. `RuntimePolicyAboveCeilingError` settles with `runtime-mode-above-ceiling`; other errors propagate. Then re-checks the attempt is still `starting`. The policy resolved in step 1 is reused.
10. **Abandoned provider turns** (1522-1588). If any: when `providerSessions.get(sessionId)` is live, call `liveSession.interruptTurn({providerThread, providerTurnId, requestRuntimeRestart: true})` on the latest one. Failure propagates if `willRetry`, else settles with `provider-turn-recovery-failure`. Then write every abandoned turn as `interrupted` (direct write #3). The local `providerTurns` copy is patched.
11. **Baseline** (1586-1600). `findBaselineSourceOrdinal`, then `runExecution.forkBaseline({appThread, run, checkpointScope, sourceOrdinalWithinScope})`. This is an effect awaited later. Comment: "Opening a session does not prompt the provider, so the workspace is still unchanged." When `run.startedAt` is already set nothing is captured: "A restarted run may already have edited the checkout".
12. **Open the session** (1601-1660). `brokenNativeThread` = provider thread status `error`. `opensFreshSession` = broken, has a native ref, and the session is not live. `providerSessions.open({threadId, providerSessionId, modelSelection, runtimePolicy, expectedDriver, resumeFromSession?, initialNativeThreadId? (omitted when broken), initialProviderItemIdentityVersion?})`. Failure: propagates if `willRetry` unless it needs sign-in (`ProviderAdapterOpenSessionError.requiresSignIn`) or the workspace is missing (`ProviderWorkspaceMissingError`); otherwise settles with `provider-session-open-failure`. Re-checks `starting`. Admission is checked first (`RETRY_ADMISSION`), and `open` also gets `initialTurnAllowsPromptSuggestions`.
13. **Empty compaction after open** (1662-1695). The session has no `injectHistory`, the message is `/compact`, and a `full_thread_summary` handoff is not delivered to this native thread: settle failed with a `compaction` item "Nothing to compact yet".
14. **Cut turns** (1696-1786). Start from `unsettledStoppedProviderTurn`. While `session.nativeTurnKept` is defined and returns false (errors count as false), collect the turn and step back to the earlier one. If any were dropped: write each dropped provider turn with `promptDropped: true`, and remove `delivery` from inline handoffs delivered to this native thread that targeted a dropped run or were updated since the earliest cut attempt started (direct write #4). Then await `baseline` ("The restarted start captures the same baseline; never let the two write at once") and return `CUT_TURN_SETTLED`.
14b. **Prepared compaction** (1787-1838, `applyPreparedCompaction` 776-955). If the session can apply one and nothing forbids it (cut or abandoned turns, fork, handoffs, side chat, manual resume, fresh context, restart continuation, steering restart, provider thread `error`, another active run on it), `backgroundCompactions.ready` may give a copy. A `/compact` run then ends `completed` without a provider turn; otherwise the provider thread is switched (run stays `starting`) and `start` returns `CUT_TURN_SETTLED` after awaiting the baseline. Off unless `backgroundCompactionEnabled`.
15. **Prompt text** (1862-2025). `promptMessage = withMessageReferences(providerMessage, session, opensThread)`; `restartSteerPrompt` returns `promptText` (unread steers and the message, each with sender note and composer context, joined by blank lines; a user part after an agent part is prefixed "User message:"), `promptAttachments` and `carriedSteerMessageIds`. `slashCommand = isSlashCommandMessage`. `goalCommand` applies only if the driver is `codex`, `claudeAgent`, or supports native goals. `userText` = `promptText`, plus `outputInstructions(run.outputSchema)` unless there is no schema, it is a goal command, or it is a provider command. `noteContinuation = isRestartNoteContinuation(...)`. `turnContext` = the server-failure interrupt note, the stopped pull-request watches note, `scheduledResponseContext` (the previous scheduled run answered in another session and a person replies), and the restart-cancelled background work and stopped delegated task notes. Stopped tasks are read only if a Stop disposed some; a failed read fails the start. Token cap = `handoffTokenCapConfig`, falling back to `DEFAULT_HANDOFF_TOKEN_CAP` (16,000).
    - `handoffContextForThread` (2026-2187) computes context usage for the handoff (same native thread, same model selection, telemetry reuse through `session.canReuseContextUsage`, `session.getModelContextWindow`), delivered and covered item ids, accepted attempts, native and legacy input run ids, missed runs, and a lazy `budget` (`handoffBudget`, using `getTurnStartHistory` for an estimate when usage is unknown).
    - `prepareRetryHandoff` (2188-2255) builds a `delta_since_target_last_seen` handoff of missed runs' items (none if the resume already fell back, unless there is a rewound handoff), plus missed attachments from runs after the last accepted non-slash prompt.
    - `prepareRecoveryHandoff` (2256-2315) builds a `full_thread_summary` with transfer type `provider_resume_fallback`, cached.
    - `withRecoveryHandoff` (2316-2331) orders it as: earlier pending handoffs, then the summary, then this run's handoffs.
    - `recoveryRecords` (2332-2425) produces the handoff, a `handoff` turn item "Recovered context" at a `run_start` position, and `context-handoff.updated` + `context-transfer.updated` events.
16. **Load the provider thread** (`loadProviderThread` 2426-2947):
    - **(a) Native fork** (~2430-2600; a side chat now counts too). Read the source thread. If the source run is completed or waiting, and the source is not busy (or `canForkBusySourceNatively`), call `session.forkThread(...)` (rolled-back turns excluded). If that fails: propagate when `willRetry`; otherwise log, record the failure and fall through. Build a portable `full_thread_summary` handoff from the source history, call `session.ensureThread` (with `forceNewNativeThread` and a cleared native ref if the fork failed), and write the handoff, transfer `resolved_portable` and an optional "Native fork failed" `system_notice` (direct write #5, **unguarded** `eventSink.write`, 2563).
    - **(b) No native ref** (~2620). `session.ensureThread({..., existingProviderThread: providerThread})`. Comment: "Pass the stored provider row for adoption; adapter-minted duplicates make activeProviderThreadId flap."
    - **(c) Resume** (~2640-2945). A session with `retryRestartLoad` is first told which run a restart load is for. Skip the resume (treat it as failed) if delivery is uncertain (a pending delivery to this native id), `nativeSessionLacksKeptTurns` (the provider cannot roll back its conversation and kept turns are missing), or `rejectedHistory` (Codex only: the previous accepted run failed, was interrupted or cancelled on this native thread with an `invalid_encrypted_content` or rejected-audio error; "The native resume RPC can succeed while persisted input still rejects every turn"). Rejected history with pending background work fails via `ContextHandoffBackgroundWorkError`. Otherwise call `session.resumeThread({providerThread, threadId, modelSelection, runtimePolicy, importedNativeSession})`.
        - On success: a dry-run `deliverContextHandoffs(persist: no-op)` checks whether the handoffs fit the budget. If they fit, return. If not, try a fresh thread with the recovery handoff. If that does not fit either, keep the resumed thread. If it fits but the session has pending background work, fail.
        - On success while the native session lacks kept turns but nothing has prompted it (`nativeSessionUnprompted`, so no skip): write the recovery events (direct write #6, 2785) and keep the resumed thread.
        - Then (failure, or a fresh session that fits): re-check `starting`. `ProviderAdapterThreadInUseError` or an unknown outcome fails the start ("A fresh session would split the conversation"). Log "Recovering provider context in a fresh native session" with a reason.
        - Unless the provider thread is already `error`, write it as `error` (direct write #7, 2863). Comment: "Until a replacement starts, a retry must not resume or prompt the abandoned native session."
        - `providerSessions.forgetLoadedProviderThread`, then `session.ensureThread({existingProviderThread: {...providerThread, nativeThreadRef: null}, forceNewNativeThread unless opensFreshSession && the resume failed})`.
        - If the replacement has the same native id, forget it and settle with `provider-thread-load-failure` (never retried).
        - Otherwise write `recoveryRecords().events` (direct write #8, 2935), set `effectiveHandoffs`, `resumeFellBack = true` and `recoveryTurnItem`.
    - `loadFromProvider` (1839-1861): failure propagates if `willRetry` and the outcome is not unknown, otherwise settles with `provider-thread-load-failure`.
17. **Native resume unavailable** (2948-3055). Re-check `starting`. Compute `carriesPendingContext` (handoffs, retry handoffs or attachments, side chat, restart note, note continuation). A manual resume with no unsent message, no `session.resumeTurn` and no pending context settles with `resume-unsupported`. Also now: attachments of earlier failed or interrupted runs on another provider thread that a handoff covers and nobody answered ride on this prompt (`handedOffAttachments`), and they and a redelivered side-chat handoff count as pending context.
18. **Running transition** (3057-3253). Build `runningProviderThread` (status `active`, context usage, first and last run ordinals, handoff ids, `forkedFrom` cleared on fork fallback), `runningRun` (status `running`, `startedAt`, `contextHandoffId` for a rewound handoff), `runningAttempt` (`nativeThreadId`, `startedModes`), `runningRootNode`. Events: `provider-session.updated`, `provider-thread.updated`, the fork transfer `consumed` (`native_fork`) when it applies, the recovery turn item, `run.updated`, `run-attempt.updated`, `node.updated`, plus moved rewound-handoff and user items. One guarded write (direct write #9). Uncommitted means return.
19. **Hand over to run execution** (3254-3640). `deliverySession` = `makeDeliverySession(session, startWithHandoffs)` if `carriesPendingContext`, else `session`. Return `runExecution.startRootRun({commandId: "command:effect:provider-turn.start:<runId>", appThread, providerSessionId, session, run, rootNode, checkpointScope, providerThread, attempt, attemptId, baseline: providerSessions.holdForTurnStart(…, baseline), recoverLostNativeSession, loadInheritedBackgroundTurnItems, relatedThreadIds and relatedProviderThreadIds (routable subagents), providerTurnOrdinal (`nextProviderTurnOrdinal`), readLatestProviderTurnOrdinal, resume, nativeThreadHasTurns, the run controls, loadDroppedInlineHandoffs, loadUnsettledWork, message {messageId, text: userText, attachments: promptAttachments, carriedSteerMessageIds?, createdBy, creationSource, scheduledTaskId?, senderThreadId?}, modelSelection, runtimePolicy})`.
    - `startWithHandoffs` (3284-3455):
      1. `deliverContextHandoffs({handoffs: effective + retry, deferInline: compact or slash, providerThread, runId, budget, alreadyDeliveredItemIds, inject: session.injectHistory?, persist: persistHandoff})`.
      2. Re-check `running`.
      3. Record `inlineDeliveredHandoffs` (retry handoffs as `superseded`, plus the side chat) **before** the start.
      4. Context = delivered context + side-chat summary + `turnContext`. `missedAttachments` are prepended. `prompted` = there is context or missed attachments. A prompted resume with empty text uses `RESUME_PROMPT`.
      5. Call `session.resumeTurn` (unprompted resume) or `startTurn`/`compactThread`, with text `withInlineContext(context, requestText)` (raw `userText` for slash commands) and `inlineContextLength`.
      6. On a prompt-refusal or native-load error, run `delivery.unsent` to restore the handoff markers.
      7. Under `inlineDeliveryLock`, unless `promptDroppedOnTerminal`, record `delivery.delivered` and the side-chat inline delivery (direct write #10, `persistHandoff`, unguarded). Failures are only logged: "After provider acceptance, failed delivery bookkeeping must not stop live ingestion."
    - `recoverLostNativeSession` (3456-3566): if the start (not the resume) found the native session gone, nothing was prompted, the resume did not already fall back, the outcome is known, the run is `running` and there is no pending work, then `ensureThread({forceNewNativeThread: true})`. Write the recovery events, the updated provider thread and the attempt's `nativeThreadId` (direct write #11, guarded on `running`), switch `deliveryTarget`, and call `startWithHandoffs` again.

### The 11 direct event writes in ProviderTurnStartService

| # | Line | Purpose | Guard |
|---|---|---|---|
| 1 | 751 (`writeBeforeStart`) | turn-item (error, compaction or command_execution) + run, attempt and node to `completed`/`failed` (none of the three for `starting`) + optional provider-thread and extra events. When it settles: `launches.finish`, `turnAnalytics.runSettled`. Used by steps 5, 6, 6b, 13, 14b, every `settleStartFailure` signal, and `failStartingRun`. | `writeIfRunCurrent` attempt + `starting` |
| 2 | 1163 | Retire side-chat handoffs (`superseded`). | attempt + `starting` |
| 3 | 1563 | Abandoned provider turns to `interrupted`. | attempt + `starting` |
| 4 | 1738 | Cut turns `promptDropped`; inline handoff deliveries removed. | attempt + `starting` |
| 5 | 2563 | Fork portable fallback: handoff + transfer `resolved_portable` + optional notice. | **none** (`eventSink.write`) |
| 6 | 2785 | Recovery handoff onto a resumed, never-prompted session. | attempt + `starting` |
| 7 | 2863 | Provider thread status to `error` before replacement. | attempt + `starting` |
| 8 | 2935 | Recovery handoff + `provider_handoff` transfer. | attempt + `starting` |
| 9 | 3242 | Running transition (session, provider thread, transfer, items, run, attempt, node). | attempt + `starting` |
| 10 | 3258 (`persistHandoff`) | Handoff delivery bookkeeping. | **none** |
| 11 | 3505 | Lost-native-session recovery. | attempt + `running` |

`settleStartFailure` signals: `worktree-recreate-failure`, `worktree-setup-failure`, `runtime-recovery-read-failure`, `runtime-mode-above-ceiling`, `provider-turn-recovery-failure`, `provider-session-open-failure`, `provider-thread-load-failure`, `resume-unsupported`. Other signals: `removed-worktree-compaction`, `background-compaction`, `expanded-input-too-long`, `empty-compaction`, `provider-sign-out`, `provider-turn-start-failure` (in `failStartingRun`).

### Adapter and session calls, in order
`providerSessions.get` → `interruptTurn` (abandoned turn) → `providerSessions.isLive` → `providerSessions.open` → `session.nativeTurnKept` (loop) → `forkThread` / `ensureThread` / `resumeThread` → `hasPendingBackgroundWorkForThread` (or `hasPendingBackgroundWork`) → `providerSessions.forgetLoadedProviderThread` → `ensureThread(forceNewNativeThread)` → (in budgeting) `getModelContextWindow`, `canReuseContextUsage` → hand over. Inside run execution, the first start goes through the delivery wrapper: `injectHistory` → `startTurn` / `resumeTurn` / `compactThread`.

### Failure handling and retries
- `willRetry: true` makes recoverable failures propagate instead of settling the run. The effect worker retries; on the last attempt it calls `failStartingRun` only for a `ProviderTurnStartError` carrying `attemptId` and `rootNodeId` (else the effect fails). When it gives up, it calls `failStartingRun` (3805-3851; also used when a provider account handoff cannot release the source thread): reread, verify the run is still `starting` with the same attempt and root node, then `writeBeforeStart` with "Turn failed to start" / `START_GAVE_UP_MESSAGE`.
- `outcomeUnknown` errors are never retried and never trigger a fresh session.
- Uncommitted guarded writes always return quietly, because another writer won.

---

## 3. Thread launch (ThreadLaunchService)

### Entry
The `launchThread` RPC reaches `ThreadMessageIntake.launchThread` (attachment claims), then `ThreadLaunchService.launch`.

### `launch` (`ThreadLaunchService.ts:~1567-1917`, `Effect.uninterruptible`)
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
11. If there is a message and no `run.created` came back, dispatch `message.dispatch{commandId: "<id>:initial-message", dispatchMode: {type: "defer_start", workspaceStrategy}}`. For agent launches it runs under `DispatchModeLimit{runtimeMode, interactionMode}`, because "An agent's launch can land on a thread that a replay, or a concurrent launch with the same key, created with broader modes." `messageWasAlreadyAccepted` comes from the receipt or `replayed`. No run means "accepted without a durable run". The project check after the claim fails as `verify-thread` when this fresh claim carried the message.
12. Schedule preparation if there is a run, or there is no receipt, or an empty worktree launch is retried while the thread has no worktree (under command id `<commandId>:resume:<uuid>`), and `reservePreparation` succeeds. If the run is no longer `preparing`, release the reservation. A retry prepares the **accepted** run's `workspacePreparation`, not the retry's own strategy (1730-1750), and reuses a bound worktree for root. `linkOrigin` comes from the committed thread. `askedByAgent` comes from the accepted run's message.
13. Return `{threadId, projection, resumed, sequence?}`. `resumed` is the message's accepted state; with no message it is receipt-or-replayed.

### `schedulePreparation` (1441-1490)
- For worktree or reused worktree: `setupTracker.holdWorkspace(threadId)` **before** forking ("so a message sent once the launch returns sees the pending worktree").
- With a run and a worktree: record `afterSequence`, require the run to be `preparing`, then `raceFirst(prepare, stream of run.updated for this run with interrupted/cancelled → interrupt)`.
- `onError` calls `failPreparedRun` (interrupt becomes "Worktree setup cancelled."); with no run and a held workspace it first calls `setupTracker.failWorkspace`. `ensuring` releases the workspace hold and the reservation. Forked in `preparationScope`.

### `prepareInBackground` (643-1346)
1. Resolve the project, else "Project no longer exists."
2. `setupTracker.begin`: worktree stages `WORKTREE_SETUP_STAGE_ORDER`; reused worktree stages `setup-script, agent`.
3. **Branch** (738-758). For a worktree with no requested branch: `buildTemporaryWorktreeBranchName(uuid)`. In `static` or `custom` naming mode: `formatGeneratedBranchName(last 8 chars, {mode, prefix})`. Otherwise `launchBranch`.
4. **Early LLM branch name** (763-775). If not reused, there is a message, it is a worktree or existing worktree, and the branch is temporary: fork `generateBranchNameFor` now (`textGeneration.generateBranchName` with the naming settings and the source-control writer or text-generation model selection; `responseTimeout` 20 s).
5. **Worktree** (776-988):
   - `taskFolders.plan` (uncapped for a scheduled run). Dispatch `prepared-run.progress{commandId: "<id>:progress:worktree", phase: "worktree"}`.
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

`Orchestrator.ts:~14790–15245` handles `prepared-run.progress`, `prepared-run.release`, `prepared-run.fail` and `prepared-run.retry`. These are command names, not event names: they write `turn-item.updated`, `run.updated`, `run-attempt.updated`, `node.updated` and `checkpoint-scope.created` as appropriate. `ws.ts:~2617` exposes the separate `subscribeWorktreeSetup` stream and `worktreeSetup.cancel` call; progress snapshots are not stored orchestration events.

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

### Around `Orchestrator.dispatch` (`ThreadManagementService.ts:~925-937`)
1. `ensureCommandTranscripts`: loads the legacy v1 transcript of the threads in `existingThreadIdsForCommand` (a no-op in the default `layer`).
2. `assertDispatchTargetEnabled` (870-923): a provider-instance check for `thread.metadata.update` with `continuation`, `message.dispatch` (the command's or the thread's model selection), `delegated_task.request` (parent's project), and `prepared-run.release`/`retry` (the run's `providerInstanceId`). Skipped when a receipt exists, "so settings cannot reject accepted retries".

No other validation, enrichment or fan-out. **There are no archive or delete paths and no cleanup of worktrees, sessions or attachments in this file.**

### `sendToThread` (991-1156)
- `startsNewTurn` = `freshContext` or `outputSchema`. Such a send in `steer`/`restart` mode is forced to `queue`.
- Rejects archived threads and invalid output schemas (`outputRequestProblem`).
- Steering target = `latestSteerableRun`. An explicit steer or restart with no target fails, unless a receipt exists.
- dispatchMode: `restart_active` or `steer_active{targetRunId}`; else `queue_after_active` (queue mode, or a new turn while a run is steerable); else `start_immediately`.
- `worktreeRestore.restore(thread)` before every send except `steer_active`, a missing target or a compaction command ("Turn start would fail on its own after the send reported success"). A failure fails the send unless a receipt exists.
- `dispatch(message.dispatch{..., deliveryIntent: "auto" for auto, explicitQueue for queue})`.
- Reads back the message, its run and the `user_message` item. A missing one (other than a queued run with no item) is `ThreadManagementDurableRunProjectionError`.
- `delivery`: `restarted` (if this command's events include a `run_interrupt_request` for a different run: the provider lacks interrupt-and-restart), `queued`, `started`, `restarted` or `steered`, from `inputIntent`; `steered` adds `read` (the item completed later than it started).

### Other paths: what each dispatches or calls

| Path | Commands dispatched | Direct non-event calls |
|---|---|---|
| `submitRunOutput` 1194-1259 | `run.output.submit` (receipt replay with `value: null`, or validated value) | - |
| `waitForThread` 1261-1565 | - (reads and event streams) | - |
| `settleAfterRun` 1567-1709 | `thread.settle{commandId: "server:settle-after-run:<runId>:<seq>", expectedLatestRunId}` | - |
| `settleThread` 1711-1729 | `thread.settle`, or forks `settleAfterRun` when `byOwnAgent` and a run is active (returns `{settlesWhenTurnEnds: true}`) | - |
| `interruptThread` 1731-1808 | `run.interrupt`, `queued-run.cancel`, or `orchestrator.interruptRunFollowingRestart` | - |
| `forceStopThread` 1810-2003 | `run.interrupt{allowAlreadySettled}` or `thread.background-work.settle` (`"server:force-stop:<runId>:<ms>"`) | under `threadDispatch.withLock`: `agentScope.kill(threadId)`; after: `sessions.detach` (shared sessions), `sessions.releaseUnlessBusy{keepIf: laterRunActive}` |
| `stopWorkflow` 2005-2089 | - | under the thread lock: `runtime.stopTask` (15 s). Only `provider_native` + `claudeAgent` workflow subagents. Mode limit checked under the lock. |
| `awaitBackgroundTasks` 2091-2157 | - | `runtime.awaitBackgroundTasks` (15 s) |
| `stopDelegatedTasks` 2211-2309 | `thread.stop{stopDelegatedTasks: false}` per child (recursive), `delegated_task.remote.complete`/`remote.stop` | - |

Note: `submitRunOutput`, `interruptThread` and `forceStopThread` call `orchestrator.dispatch` directly in places, skipping this service's `dispatch` wrapper. **This service makes no direct event writes.**

### `waitForThread` details (1261-1565)
Takes `afterSequence` before the first read so no update is missed. Follows restart-continuation chains (`latestRestartContinuation`, `restartContinuationPending`). `untilOutput` keeps waiting while a completed run owes its output. `untilDelegatedWorkSettled` uses `delegatedTaskProgress` over runs, messages, subagents and provider threads, excluding later runs started by unrelated sends (1175-1215). It waits on streams of `run.updated`, `thread.deleted`, optionally `run.output-submitted`, `subagent.updated` and `provider-thread.updated`, plus `awaitRestartContinuation`. Timeout is `max(1, timeoutMs)`. After a timeout it re-reads, so only a run that is still active counts as timed out.

### `settleAfterRun` details (1567-1709)
Waits up to 24 h for the run. Gives up if the run didn't complete, or if a steer was read after the request. `trySettle`: an explicit `thread.unsettled{settledOverride: "active"}` after the request cancels it. A PR watch started after the request cancels it. Later non-automatic messages or runs cancel it. Later automatic runs still active mean "not yet". Otherwise `orchestrator.settleThreadIfUnchanged` (same command id, guarded by `expectedLatestRunId` and the request time and sequence); `OrchestratorDispatchError` and `CommandPreviouslyRejected` mean "not yet" ("A notification can start between the projection read and the guarded dispatch"). Re-evaluated on each `run.updated`, up to 24 h.

---

## 5. Settlement (ThreadSettlementService)

### State model (projection fields used)
`settledOverride` (`"settled"`, `"active"` or null), `settledAt`, `pinnedAt`, `autoSettleDisabledAt`, `snoozedUntil`, `snoozedAt`, `lastSnoozeWakeAt`, `archivedAt`, `deletedAt`, `pendingRuntimeRequest`, `pendingGuestMessageCount`, `activityRunStatus`, `pendingBackgroundTasks`, `pullRequests` (links with snapshot and watch), `linkedPullRequest`, `branchPullRequest`, `branch`, `worktreePath`, the `latest*At` fields. Manual `thread.settle`/`unsettle` and `thread.auto-settle` are Orchestrator commands; this service only issues `thread.auto-settle{commandId: "server:auto-settle:<threadId>:<uuid>", snapshotAt: thread.updatedAt, settledAt?}`.

### Candidate rules (`isAutoSettlementCandidate`, 185-200)
All of these must hold:
- not archived, `settledOverride` null (or `active` with a live snooze), not pinned, auto-settle not disabled;
- no pending runtime request, no pending guest messages ("settling would hide the Request");
- no `activityRunStatus`;
- `backgroundWorkHoldsCompletion` false, and no PR watch task ("Settling ends a watch, which would silently drop a reviewer's later comments");
- not `threadHasQueuedTurnStart`.

### Snooze (`ProjectionStore.isSnoozed`)
Snoozed while `snoozedUntil > now`, except:
- a pending guest message wakes the thread (the snooze stays stored);
- a pending runtime request wakes it, unless it is a `user_input` request created before the snooze;
- a `failed` thread whose run completed after the snooze (or with no snooze time) wakes it.

### Decision (`resolveAutoSettlementAt`, 274-317)
1. A visible link that is open or never synced (null snapshot) means only inactivity can settle.
2. Otherwise the latest terminal link the thread owns (`latestOwnedPullRequest`), else the looked-up PR, supplies the state.
3. Not a candidate: null.
4. A PR that settles (`pullRequestSettles`) returns settledAt = activity time. Snooze does not block this.
5. Snoozed: null.
6. `autoSettleKeepPullRequests` and the thread has any PR: null.
7. `autoSettleAfterDays` null: null.
8. Inactivity time = latest of activity, `lastSnoozeWakeAt`, and an expired `snoozedUntil`. Settles if older than `now - days * DAY_MS`.

### Sweep (`sweep`, 405-795)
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
- **The branch lookup is a hosted pull request query, not a git check.** `git.branchPullRequest` (`GitManager.ts` ~4164-4225, `lookupBranchPullRequest` 3757-3927) reads git for the branch's upstream ref, its remotes and the default branch (`for-each-ref`, `config`), then asks the host CLI for the branch's pull requests (`findLatestPrForHeadContext` 2575-2626, `provider.listChangeRequests`). Whether a branch is merged or closed comes from the host, never from git history alone. A repository with no remote answers null; the default branch never answers merged or closed. `confirmTerminal: false` returns a remembered terminal answer unconfirmed; otherwise a terminal answer is confirmed with a fresh git read and kept until the branch's ref or the remotes change (`settledPrLookupByBranchKey`).
- On GitHub (`GitHubSourceControlProvider.listByHead`) the query is the GraphQL document `PullRequestsByHead` (all three states, `first: 100`), sent through `gh api graphql` with its fields aliased `_0_`, `_1_`, …: the provider batches lookups that arrive within 500 ms, up to 25 per document. An owner-qualified head (`owner:branch`, used for the default branch) is a REST read instead, `repos/{o}/{n}/pulls?head=…&state=…&sort=created&direction=desc&per_page=100`. The repository comes from `git remote -v` and the `remote.*.gh-resolved` marks (`gitHubRepositoryResolution.ts`): a mark wins, then `upstream`, `github`, `origin`. Answers are cached in `prLookupCache`: 60 s for an open pull request, 5 min otherwise, and failures back off from 20 s up to 15 min. The git reads are kept for 5 min, until `invalidateStatus` bumps the checkout's epoch. talia ports this in `talia-pull-request` (`branch/`), for GitHub only, sending one document per lookup.
- Every outcome but an open pull request settles a deferred thread: a null answer, a skipped group (`undefined`) and a failed lookup all end in `settleDeferred` or `settleThread(thread, null)`.
- `noPullRequestRechecks.ts` (57 lines): a scheduled sweep looks up every branch that last had a pull request, plus at most 4 others that are due, longest unread first (ties: most recently active). A branch without one is due `clamp((now - activity) / 12, 30 min, 24 h)` after its last read. A branch is stamped when selected, so one that keeps failing cannot hold a place. Entries for branches no longer in a full sweep's groups are dropped.

### Triggers (`processEvent` 1091-1150, `start` 1152-1191)
- `thread.settled`: `cleanUpSettledThread`, then a full sweep. `thread.archived`/`deleted`: full sweep.
- Per-thread sweep on: PR link updated or synced, issue synced, `provider-session.detached`, `run.background-work-cancelled`, `subagent.updated` (once inactive), `provider-thread.updated` (when background work no longer holds completion), `turn-item.updated` (when it can end background work; a finished `command_execution` matching a source-control `changeRequestCloseCommand` marks the thread shell-closed for a fresh read), `provider-session.updated` (not starting or running), `run.updated` (completed, interrupted, failed, cancelled, rolled_back).
- `start` forks: re-run unstarted settle scripts; a full sweep every 1 minute; a full sweep when the settings key changes; `runSweep(event)` per PR merge; `pauseQuietReads` on PR refreshes; the domain event stream.
- Comment (759-760): "A thread that just stopped must not wait behind a full sweep or another thread's host reads: clients hold it in Working only briefly, so a late settle makes it appear and then vanish." Hence the separate per-thread sweeps (8 at a time).
- `drain` = full sweeps drained + per-thread sweeps empty.

### Settle scripts (`cleanUpSettledThread` 1051-1077, `runSettleScript` 865-1049)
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
- The runner with `trigger: "settle"` (`ProjectSetupScriptRunner.ts` ~504-751) differs from setup: the script is the first with `runOnSettle: true` (`settleProjectScript`); the terminal is `settle-<scriptId>-<first 8 of a UUID>`, and no earlier terminal is closed first ("Earlier settle shells may still run foreground programs"); the terminal opens with the script's `stopOnSettle` (default false); on exit 0 the terminal is closed outright, not only when idle ("Nothing closes a settle shell later"). A fenced link's thread gets `skipped-for-link`. The command wrapper, the readiness wait and the sentinel are the setup script's.

### `PendingSettleScripts` (`PendingSettleScripts.ts`, 116 lines)
- The queue is the `pending_settle_scripts` table (migration 129). The projection writes the row with the `thread.settled` event (`ProjectionStore.ts` 3224); `enqueue` upserts it again; `settle(threadId, settledAt)` deletes only the row of that settlement.
- `unstarted` is read once when the service is built, ordered by `settled_at`; `start` forks `runSettleScript` for each.
- `has(threadId)` is true while the script is queued or while a `runSettleScript` for the thread is running (`track` counts them); storage cleanup keeps the worktree while it is true.
- A script whose command was never written (`commandWritten` false) stays queued, and the service forgets that it ran, so a repeated `thread.settled` or a restart runs it again.

### Can a core-only server treat it as a no-op?
Mostly yes. It is a reactor that issues commands; no RPC calls it. Consequences:
1. Threads never auto-settle. Auto-settle is on by default: `sidebarAutoSettleOnMerge` defaults to `true` (`packages/contracts/src/settings.ts:1644`) and `sidebarAutoSettleAfterDays` defaults to `DEFAULT_SIDEBAR_AUTO_SETTLE_AFTER_DAYS`, 7 (`settings.ts:116`, `1656-1658`). `sidebarAutoSettleKeepPullRequests` defaults to `false` (`settings.ts:1641-1643`). So `autoSettlementConfigured` is normally true.
2. Terminals would not close on settle, and no settle scripts would run.
3. The Orchestrator must still accept `thread.settle`/`thread.unsettle` and project the settlement fields, because the client sends and reads them.
4. The client has its own copy of the 2-minute queued-start grace (`packages/client-runtime/src/state/threadSettled.ts:45`, `hasQueuedTurnStart` with the same clock-skew bound), so shell fields `latestUserMessageAt` and `latestRun*` (requested, started, completed) must be correct.

---

## 6. ThreadMessageIntake (`ThreadMessageIntake.ts:~143-418`)

`dispatchCommand(incoming, sender{managesProviders})` (a `queued-run.edit` or `message.dispatch` with a receipt replays when the claim can no longer be made):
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

`launchThread` (358-418): validate limits. Without pending uploads, launch directly. Uploads require `threadId`. Claim, remap context, launch, release unused against `projection.messages[].attachments`. On error, release if `ProviderInstanceDisabledError`, or if the operation is `resolve-project`/`read-receipt`, or if `create-thread`/`dispatch-message` failed with a known pre-commit cause. A projection error under `create-thread` doesn't count: "Projection errors under create-thread can occur after the message commit."

`dispatchWasNotAccepted` tags: `OrchestratorCommandRejectedError`, `ThreadAlreadyExistsError`, `ProjectionError`, `ProviderAdapterError`, `CommandPreviouslyRejectedError`, `CommandIdConflictError`, `SubagentThreadReadOnlyError`, `ThreadMovedError`, `ThreadAboveModeLimitError`, `ProviderSelectionBusyError`, `RuntimeModeAboveCeilingError`, `ThreadManagementProviderInstanceDisabledError`, `ThreadManagementWorktreeRestoreError`, `OrchestratorSteerBlockedByQuestionError`.

---

## 7. Timers, timeouts, limits, thresholds

| Value | Where | Purpose |
|---|---|---|
| 20 s | `ThreadLaunchService.ts:82` | Timeout for LLM branch-name generation ("a rate-limited provider would hold it for minutes") |
| 1,000 ms | `ThreadLaunchService.ts:942` | Submodule clone-progress update throttle |
| exponential 1 s, cap 30 s, unbounded | `ThreadLaunchService.ts:1477-1483` | Retry of the `prepared-run.fail` write while the run is `preparing` |
| 1 minute | `ThreadSettlementService.ts:1170` | Full settlement sweep interval |
| 5 minutes | `ThreadSettlementService.ts:62` | Max wait holding the settle-script slot |
| 24 h (`DAY_MS`) | `ThreadSettlementService.ts:61` | Multiplier for `autoSettleAfterDays` |
| 8 | `ThreadSettlementService.ts:518, 558, 564, 792, 827` | Sweep, lookup and invalidation concurrency; per-thread sweep slots |
| 1 | `ThreadSettlementService.ts:856` | Settle scripts run serially |
| 30 min | `QUIET_AFTER_MS` (`PullRequestSyncReactor.ts:51`) | Open PR with no update this long counts as quiet |
| 5 min | `QUIET_SYNC_INTERVAL_MS` (`PullRequestSyncReactor.ts:52`) | Quiet PR re-read cadence; also the pause after a merge or refresh |
| about 1 minute | comment, `ThreadSettlementService.ts:373-374` | Branch lookup caches an open PR (cache itself not read) |
| 2 min | `QUEUED_TURN_START_GRACE_MS` (`Orchestrator.ts:938`) | Queued-turn-start window; absolute value bounds clock skew |
| 24 h | `ThreadManagementService.ts:692` | `settleAfterRun` wait for the run and for settling |
| 10 s | `ThreadManagementService.ts:694` | Force-stop wait for session release before reporting `releasing` |
| 15 s | `ThreadManagementService.ts:2077, 2138` | `stopTask` and `awaitBackgroundTasks` timeouts ("cannot hold the thread lock") |
| 2 permits | `ThreadManagementService.ts:821` | Concurrent transcript exports ("can otherwise hold every SQLite reader") |
| 50 MiB | `PROVIDER_SEND_TURN_MAX_FILE_BYTES` (`packages/contracts/src/chatAttachment.ts:18`) | Transcript export size limit |
| `max(1, timeoutMs)` | `ThreadManagementService.ts:1557` | Caller-supplied wait timeout |
| 120,000 chars | `PROVIDER_SEND_TURN_MAX_INPUT_CHARS` (`chatAttachment.ts:14`), `ProviderTurnStartService.ts:1225-1242` | Prompt length after quote expansion |
| 16,000 tokens | `DEFAULT_HANDOFF_TOKEN_CAP` (`packages/provider-core/src/server/handoffBudget.ts:15`), `ProviderTurnStartService.ts:2023-2025` | Default handoff budget cap (overridable by `handoffTokenCapConfig`) |
| `rowLimit: 1` | `ThreadMessageIntake.ts:~84` | Guest-message snapshot read |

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
- "Pass the stored provider row for adoption; adapter-minted duplicates make activeProviderThreadId flap." (`ProviderTurnStartService.ts:2634`)
- The provider returned its existing session when asked for a fresh one (`ProviderTurnStartService.ts:2905-2928`); now never retried and the load is forgotten first.
- "The native resume RPC can succeed while persisted input still rejects every turn." (`ProviderTurnStartService.ts:2685`)
- "Until a replacement starts, a retry must not resume or prompt the abandoned native session, even when opening the replacement fails (an initialize timeout)." (`ProviderTurnStartService.ts:2859-2860`)
- "A cancel must see the renamed branch, or its cleanup deletes the old name." (`ThreadLaunchService.ts:~1089`)
- "A full disk rejects this write as well … hold the thread's queue until a restart." (`ThreadLaunchService.ts:1462-1464`)
- "Tasks saved before the base followed the repo's default branch kept 'main', and a base branch can be deleted after it was recorded." (`ThreadLaunchService.ts:625-630`)
- "A worktree folder can outlive its .git, and git there fails with not_a_repository." (`ThreadSettlementService.ts:546-547`)
- "A shell merge or close sends no event"; "Azure's updatedAt never moves while open"; "one `az` per read on Azure DevOps". (`ThreadSettlementService.ts:373-386`)
- "a late settle makes it appear and then vanish." (`ThreadSettlementService.ts:813-814`)
- "Older versions also stored subagent replies as history handoffs." (`ProviderTurnStartService.ts:1000-1001`)

### Ordering requirements
- Hold the workspace **before** forking preparation (`ThreadLaunchService.ts:1514`).
- `launch` is uninterruptible between committing the message and scheduling preparation (1805-1807).
- Workspace metadata is written uninterruptibly before release; release and dispatch are uninterruptible together (1014, 1232-1245).
- Join the branch rename before releasing the run (1229).
- Turn start: record inline handoffs before `startTurn`, serialized with dropped-prompt restoration under `inlineDeliveryLock` (`ProviderTurnStartService.ts:3327, ~3400-3440, 3614-3620`).
- Mark the provider thread `error` before opening a replacement (2269-2289).
- The recovery turn item is shown only with the running write (2489).
- Hold the workspace lease only during startup; worktree setup runs outside it and re-enters (1072, 2958).
- Await the baseline before returning `CUT_TURN_SETTLED` (1422-1423).
- Recovery summary ordering: earlier pending handoffs, then the summary, then this run's handoffs (1773-1780).
- Settlement: `fullSweepPending` is cleared at the start of a sweep so events during it can request one follow-up (762-763).

### Races explicitly guarded
- Every `eventSink.writeIfRunCurrent` (active attempt + expected status). Uncommitted means return quietly.
- `isCurrentAttemptInStatus("starting")` re-checks after each long await (1164, 1291, 1952, 2241, 2357), and `"running"` inside the start (2645, 2782).
- `expectedBranch`/`expectedWorktreePath`/`expectedEmpty` on metadata updates (`ThreadLaunchService.ts:1129-1130, ~1158-1159, 1388, ~1683`).
- `expectedLatestRunId` on settle-after-run (`ThreadManagementService.ts:~1682`).
- `forceStopThread` checks and kills under the thread lock. `releaseUnlessBusy` re-checks atomically with turn starts, and `keepIf` catches a promoted follow-up that hasn't marked its turn busy.
- `process/agentScope.ts:458–489` only kills active, non-shared tracked scopes. It writes `1` to the scope's `cgroup.kill` first and falls back to `systemctl --user kill --signal=SIGKILL`. A successful kill wins over the shared or releasing outcomes, but settlement and session teardown still run.
- Event-sequence snapshots taken before reads so subscriptions replay (`ThreadManagementService.ts:1270-1274`; `ThreadLaunchService.ts:1528`).
- Settle scripts re-read the thread after taking the slot and again after worktree I/O.
- The `reservePreparation` set prevents scheduling the same command's preparation twice.
- Receipt checks make retries replay (`hasReceipt` throughout; enablement skipped with a receipt).

---

## Coverage

Read in full, in consecutive chunks with no gaps:
(At `5c94125b`. At the pin only the diffs of these files were read.)
- `apps/server/src/orchestration-v2/ThreadMessageIntake.ts` lines 1-358
- `apps/server/src/orchestration-v2/ThreadSettlementService.ts` lines 1-1034
- `apps/server/src/orchestration-v2/ThreadLaunchService.ts` lines 1-1949
- `apps/server/src/orchestration-v2/ThreadManagementService.ts` lines 1-2196
- `apps/server/src/orchestration-v2/ProviderTurnStartService.ts` lines 1-3077

Outside these files, read only:
- the constant definitions found by grep: `QUEUED_TURN_START_GRACE_MS` (`apps/server/src/orchestration-v2/Orchestrator.ts:938`, `packages/client-runtime/src/state/threadSettled.ts:45`), `QUIET_AFTER_MS`/`QUIET_SYNC_INTERVAL_MS` (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:51-52`), `PROVIDER_SEND_TURN_MAX_INPUT_CHARS`/`PROVIDER_SEND_TURN_MAX_FILE_BYTES` (`packages/contracts/src/chatAttachment.ts:14, 18`), `DEFAULT_HANDOFF_TOKEN_CAP` (`packages/provider-core/src/server/handoffBudget.ts:15`);
- `packages/client-runtime/src/state/threadSettled.ts` lines 1-80;
- `packages/contracts/src/settings.ts` lines 1586-1594 and the grep hits at 1373-1374, 1413-1414, 1451, 1700, 2368-2372.

Not read: RunExecutionService, Orchestrator (beyond line 857), EventSink, AttachmentClaims, ContextHandoffService, ContextHandoffDelivery, ProviderSessionManager, RuntimePolicy, `workspaceLease.ts`, `restoreMissingWorktree.ts`, WorktreeSetupTracker, TaskFolders, PendingSettleScripts, `noPullRequestRechecks.ts`, and `packages/provider-core/src/server/ProviderAdapter.ts`. Anything above about their behaviour is inferred from call sites and comments in the five files.
