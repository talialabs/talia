> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 191/310 (61%) of cited lines unchanged, 28% churn in cited files ([drift table](drift.md)). Not yet corrected.

# ProviderSessionManager.ts and RunExecutionService.ts: session lifecycle and run execution
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: apps/server/src/orchestration-v2/ProviderSessionManager.ts and RunExecutionService.ts, both read in full
- Pass: second pass

Paths below are relative to the upstream repo root. `PSM` = `apps/server/src/orchestration-v2/ProviderSessionManager.ts` (4,229 lines). `RES` = `apps/server/src/orchestration-v2/RunExecutionService.ts` (2,444 lines). `file:line` references point into those two files unless stated otherwise.

Context assumed from earlier passes: the server is event-sourced over SQLite; commands are decided in `Orchestrator.ts` and committed by `EventSink` in one transaction; an effect worker runs outbox effects on one FIFO lane per thread. Both files here also write directly to `EventSink` with optimistic guards, outside the command path.

---

## 1. Structural maps

### 1.1 ProviderSessionManager.ts

**Module level**

| Lines | Item | What it does |
|---|---|---|
| 97–103 | constants | idle timeouts, max pin, scope-close and interrupt timeouts (section 4) |
| 105–118 | `busyTurnPrefix`, `busyTurnKey`, `OwnBusyTurns`, `isOwnBusyTurn` | busy-turn key is the string `` `${providerThreadId}#${runOrdinal}` ``; "own" means one of the given provider threads with ordinal ≤ `throughRunOrdinal` |
| 119–121 | `UNLOAD_THREAD_TIMEOUT_MS`, `PROVIDER_RETRY_STALL_TIMEOUT` | see section 4 |
| 129 | `MAX_PROMPT_SUGGESTIONS` = 256 | |
| 130–135 | `WORKING_RUN_STATUSES` | `preparing`, `starting`, `running`, `waiting` |
| 138–159 | `delegatedTaskWillWake` | true while an app-owned, active delegated task's result will still wake the thread (thread not archived or deleted, run's `delegatedCompletion.disposition` open, delivery not acknowledged/delivered/disposed) |
| 161–166 | `ProviderSessionReleaseReason` | `idle_timeout`, `runtime_error`, `manual_shutdown`, `server_shutdown` |
| 170–187 | item-type and status lists | `releasedToolCallTypes` = `command_execution`, `dynamic_tool`; `lostWorkItemTypes` adds `subagent`; lost statuses = interrupted/failed/cancelled; active = pending/running/waiting |
| 189–259 | error classes | Open, Lookup, Close, Release, Activity errors, plus `ProviderWorkspaceMissingError` |
| 261–344 | `ProviderSessionManagerV2Shape` | the service interface (section 1.1, service methods) |
| 351–375 | `LiveSessionEntry` | in-memory entry (fields listed in section 2.9) |
| 377–382 | `IdleThreadUnload` | `{threadId, providerThread, generation, fiber}` |
| 384–389 | `ProviderSessionEventSignal` | `event` or `failure(cause)` |
| 391–395 | layer options | `idleTimeoutMs`, `maxIdlePinMs`, `configureMcp` |
| 397–401 | `releaseStatusFor` | `runtime_error` → session `error`, otherwise `stopped` |
| 403–407 | `releasedRuntimeRequestStatusFor` | `manual_shutdown`/`server_shutdown` → `cancelled`, otherwise `expired` |
| 409–411 | `sessionKey` | `String(providerSessionId)` |
| 413–437 | `sessionScopedArtifactThreadId` | picks events the pump persists itself, not a run: session-scoped `provider_thread.updated`; `runtime_request.updated` with no provider turn; `node.updated` with no run but a runtime request; `turn_item.updated` that is a session-scoped `command_execution`, or a runless `approval_request`/`user_input_request` |
| 439–448 | `providerThreadRuntimeKey` | `driver:nativeId` from `nativeThreadRef`, else the provider thread id |
| 450–459 | `isLoadKeyFor` | does a load key belong to this provider thread |
| 461–479 | `providerThreadLoadKey` | `JSON.stringify({providerThread, modelSelection (normalised by runtime.normalizeThreadLoadModelSelection if present), runtimePolicy})` |

**Inside `layerWithOptions` (481)**

| Lines | Function | What it does |
|---|---|---|
| 509–534 | `withEnvironmentReferences` | expands env-var references in user MCP servers from the process environment, falling back to login-shell variables; servers with missing variables are left out with a warning |
| 555–560 | `promptSuggestionsEnabled` | settings read on each use; unreadable → false |
| 562–567 | `agentFeedbackMode` | read per turn; unreadable → `off` |
| 568–640 | `agentAccessSettings` | browser/device/tools for a thread from settings and project overrides; on any failure withholds browser, device and user MCP servers but keeps known-disabled skills off |
| 641–647 | `readLinkedEnvironments` | `undefined` if MCP configuration is off; `null` on read failure; else the boolean setting |
| 650–664 | shutdown signal | SIGINT/SIGTERM set `shutdownSignal.received` |
| 665–687 | state | `sessions` Ref map; `releaseRecordRetries` FiberSet; `nextSubscriberId`; `sessionOpen` KeyedLock by session id; `openGenerations` counter; `latestOpenGeneration` map; `threadAttachment` KeyedLock keyed `` `${providerSessionId}\0${threadId}` ``; `idleTimeoutFor`; `maxIdlePinMs` |
| 693–710 | MCP credential reservations | reference counts keyed `` `${threadId}\0${credentialId}` `` |
| 711–748 | MCP gateway | `mcpGatewayEnabled`, `routeThroughGateway`, `gatewaySignInRequiredFor` |
| 749–876 | `prepareMcpSession` | per-thread lock; reuse or issue the MCP credential and `mcpSessions.set` (section 2.8) |
| 877–898 | `clearMcpSession` | without an id: revoke the thread, clear, forget gateway; with an id: revoke that credential and clear only if it is still the thread's current one |
| 900–903 | `subscriberReleaseCleanup` | WeakMap queue → clean-up effect run after drain |
| 905–917 | `publishToSubscribers` | offer an event to every subscriber queue |
| 919–945 | `failSubscribers` | take all subscribers, offer a failure signal (`ProviderAdapterEventStreamError`, `raisedByT3: true`, optional `detachedThreadId`) |
| 950–959 | `interruptSubscribers` | clear and interrupt the queues (server shutdown) |
| 963–976 | `endSubscribers` | end the queues so consumers drain (provider-announced stop) |
| 978–979 | `cancelIdleFiber` | |
| 981–1013 | `writeProviderSessionEvents` | one `provider-session.attached` or `.updated` event per thread id; optional `onlyIf` |
| 1015–1042 | `writeIdleDetachEvent` | writes `provider-session.detached` with reason "Idle thread unloaded from the shared provider session." |
| 1044–1085 | `writeReleasedSessionEvents` | release status payload (section 2.6) |
| 1088–1095 | `releasedThreadIds` | attached threads plus the detached thread |
| 1097–1214 | `writeReleasedRuntimeRequestEvents` | expire/cancel pending live runtime requests and their nodes and items |
| 1219–1283 | `readReleasedProviderThreads` | provider threads and lost work to clean up; empty unless `backgroundTasksEndWithProcess === true` and reason is not `server_shutdown`; read failure → empty with a warning |
| 1289–1331 | `writeReleasedRosterEvents` | remove released task ids from `pendingBackgroundTasks` |
| 1336–1398 | `writeReleasedToolCallEvents` | interrupt cut-off `command_execution`/`dynamic_tool` items and their active nodes |
| 1403–1488 | `writeReleasedSubagentEvents` | interrupt cut-off provider-native subagents (and runless root turns in their child threads) |
| 1492–1562 | `writeReleasedWorkNote` | `run.background-work-cancelled` plus a `provider-runtime.continue` effect |
| 1564–1577 | `writeReleasedBackgroundWorkEvents` | roster → tool calls → subagents → work note, per released provider thread |
| 1579–1600 | `writeReleaseRecords` | session events, then request events (under the request permit), then background work; sequential; each wrapped in `Exit`, all must succeed |
| 1603–1628 | `retryReleaseRecords` | retries `writeReleaseRecords` under the session's open lock, forever (section 4) |
| 1630–1640 | `logReleaseFailure` | |
| 1645–1705 | `removeLiveEntry` | atomic compare-and-remove with keep conditions |
| 1709–1741 | `closeScopeWithin` | close a scope with a 30 s bound; if it times out, log and keep joining in a detached fiber |
| 1743–1865 | `releaseEntry` | full release (section 2.6) |
| 1867–1973 | `releaseIfStillIdle` | idle release with pinning (section 2.4) |
| 1975–1988 | `withActivityError` | |
| 1994–2025 | `scheduleIdleReleaseInternal` | cancel the old idle fiber, bump `idleGeneration`, fork a sleep then `releaseIfStillIdle`; with `providerActivity` resets `pinnedSinceMs` |
| 2027–2037 | `scheduleIdleRelease`, `touchActivity` | |
| 2039–2057 | `attachThread` | add a thread to `attachedThreadIds`; returns the runtime if newly attached |
| 2059–2088 | `removeThreadAttachment` | undo an attachment for a given runtime |
| 2090–2152 | `isProviderThreadLoaded`, `forgetProviderThreadLoaded`, `markProviderThreadLoaded` | per-thread load-key bookkeeping |
| 2154–2159 | `loadNatively` | read linked-environments setting before a native load |
| 2161–2260 | `ensureThreadAttached` | attach, prepare MCP, record credential id, write `provider-session.attached`; rollback on error |
| 2264–2291 | `markBusy` | add busy turn, clear idle fiber and pin; returns false if the entry is gone or replaced |
| 2293–2319 | `markIdle` | remove busy turn, re-arm idle release, schedule per-thread unload |
| 2321–2327 | `hasBusyTurn` | |
| 2329–2346 | `updateIdleThreadUnload` | |
| 2353–2380 | `holdThreadLoaded` | before resume/turn, bump the thread's unload generation and cancel its pending unload |
| 2382–2412 | `scheduleThreadUnload` | after a turn ends, fork the per-thread unload after the idle timeout |
| 2416–2443 | `delegatedChildArchive` | `awaiting_delivery` / `ready` / undefined for a delegated child thread |
| 2447–2513 | `unloadUnattachedProviderThreads` | unload native threads owned by other, unattached app threads, under each owner's attachment lock |
| 2515–2688 | `unloadIdleThread` | per-thread idle unload (section 2.5) |
| 2691–2769 | `unloadForLinkedEnvironments` | shared runtime: unload one idle thread whose linked-environments setting changed |
| 2772–2830 | `releaseForLinkedEnvironments` | exclusive runtime: release and reopen when the setting changed and nothing would be lost |
| 2832–2843 | `observeActivity` | log-and-continue wrapper |
| 2845–2890 | `makeEventSubscription` | unbounded queue per subscriber; close removes it and runs any release clean-up in a detached fiber |
| 2892–3175 | `decorateRuntime` | wraps runtime methods (section 2.3) |
| 3177–3209 | `persistProviderSessionUpdate` | write `provider-session.updated` to all attached threads if the runtime is still current |
| 3211–3386 | `makeRetryStallWatch` | stall watchdog for provider-announced retries (section 4) |
| 3388–3584 | `startEventPump` | the per-session event pump (section 2.7) |
| 3587–3613 | `releaseWhenRetired` | if the adapter instance is retired (reconfigured), release with `manual_shutdown` unless a replacement holds the id |
| 3616–3640 | `shutdown` + finalizer | release all with `server_shutdown`, concurrently; then close the session-scopes parent |
| 3642–3657 | `checkDriver` | error "This thread belongs to a different provider integration…" on driver mismatch |
| 3658–3671 | `lookupAdapter` | |

**Service methods (3673–4225)**

| Lines | Method | What it does |
|---|---|---|
| 3675–3678 | `checkCompatible` | driver check against the live entry or the adapter |
| 3679–3889 | `open` | section 2.1 |
| 3890–3893 | `isLive` | |
| 3894–3913 | `get` | returns the decorated runtime and touches activity |
| 3914–3923 | `close` | `releaseEntry(manual_shutdown)` |
| 3924–3956 | `closeInstance` | release every session on an instance ("Provider instance … logged out.") |
| 3957 | `release` | `releaseEntry` |
| 3958–3978 | `releaseUnlessBusy` | release unless another turn is busy; returns whether released |
| 3979–4000 | `otherWorkingThreads` | other attached threads with a working run or pending background tasks |
| 4001–4193 | `detach` | section 2.5 |
| 4194–4209 | `forgetLoadedProviderThread` | forget a load key only if it matches exactly |
| 4211–4224 | `subscribePromptSuggestion` | stream of the thread's latest suggestion; null if the thread is deleted |

### 1.2 RunExecutionService.ts

**Module level**

| Lines | Item | What it does |
|---|---|---|
| 66–87 | `ProviderEventRoutingState`, `ProviderEventRouteIdentity`, `InheritedBackgroundTurnItemRoute` | routing types |
| 94–127 | predicates | terminal provider-turn statuses (completed/interrupted/failed/cancelled), settled subagent, `NATIVE_SUBAGENT_TURN_ORIGIN`, `backgroundCapableTurnItemTypes` = command_execution, dynamic_tool, subagent |
| 130–157 | `selectInheritedBackgroundTurnItems` | unsettled background-capable items on this provider thread from earlier runs that ended interrupted/failed/cancelled |
| 162–165 | `processBoundToolCallTypes` | command_execution, dynamic_tool |
| 167–226 | subagent projection type and helpers | `streamedThreadId`, `childTurnsContinue` (failed and `childTurnsContinue === true`), empty projection, `withLinkedChildThreadId` |
| 228–341 | `cascadeTerminalizeRunOwnedSubagents` | events ending open run-owned subagents, nodes, subagent items, and child-thread items (child items get `streaming: false`) |
| 343–373 | `interruptLostToolCalls` | `turn-item.updated` to `interrupted` per tool call |
| 375–379 | `finalProviderThreadStatus` | `broken` → `error`, otherwise `idle` |
| 381–405 | `makeProviderEventRoutingState` | initial routing state |
| 407–598 | `routeProviderEvent` | pure ownership filter (section 3.2) |
| 600–632 | errors | `RunExecutionStartError`, `RunExecutionIngestError` |
| 634–688 | `RunExecutionServiceV2StartRootRunInput` | inputs including callbacks `shouldStartProviderTurn`, `shouldFinalizeRun`, `hasUnpairedRunInterruptRequest`, `loadRunInterruptReason`, `hasWorkspaceMoved`, `loadDroppedInlineHandoffs`, `loadUnsettledWork`, `recoverLostNativeSession` |
| 695–704 | service interface | `startRootRun`, `forkBaseline` |

**Inside the layer (711)**

| Lines | Function | What it does |
|---|---|---|
| 739–1095 | `writeFinalRunEvents` | final run batch (section 3.4) |
| 1097–1119 | `captureRunBaseline` | checkpoint baseline at `ordinalWithinScope = max(0, run.ordinal - 1)`; skipped for side chats; failure only logged |
| 1122–1126 | `forkBaseline` | start baseline capture on a child fiber, return its join |
| 1127–2441 | `startRootRun` | the run (section 3) |

**Inside `startRootRun`**

| Lines | Item |
|---|---|
| 1128–1133 | analytics origin |
| 1135–1145 | `refreshAfterTurn` (cached; refreshes pull requests) |
| 1146–1165 | `failedProviderTurnId`, `makeFailedTerminalEvent` |
| 1166–1227 | preparation |
| 1228–1311 | per-run state |
| 1312–1316 | `workspaceHandedOff` |
| 1317–1388 | `finalizeRootRun` |
| 1390–1432 | `loadTrackedWork`, `loadLostRootToolCalls` |
| 1435–1507 | `endWorkLostAfterRootRun` |
| 1509–1655 | `trackChildLifecycle` |
| 1656–1677 | `agentTurnsSettled` |
| 1681–1692 | `threadHasPendingBackgroundWork` |
| 1693–1722 | `shouldStopProviderEventIngestion` |
| 1725–1728 | `reservedHeldTurnItemIds`, preview activity begin |
| 1730–1808 | `routeEvent` |
| 1810–1868 | `ingestDelivered` |
| 1872–1923 | idle flush (`idleFlushTicks`, `scheduleIdleFlush`, `closeIdleFlush`, `flushIdleAssistantText`) |
| 1924–2035 | `ingestEvent` |
| 2036–2284 | consumer fiber and failure handling |
| 2289–2295 | `touchMcpCredential` |
| 2296–2321 | app context and `turnInput` |
| 2324–2331 | ownership recheck |
| 2333–2382 | choose resume / compact / start |
| 2383–2440 | run the start; failure path |

---

## 2. Provider session lifecycle (PSM)

### 2.1 What keys a session; open

- The live map key is only `providerSessionId` (409, 665). Model selection and runtime policy are not in the key. They are part of the per-thread load key (461–479); when it changes, `resumeThread` goes back to the adapter (3054–3064). Driver is checked against a live entry (3706) and against the adapter (3726).
- `open` (3679) runs under `sessionOpen.withLock(providerSessionId)`:
  1. If `runtimePolicy.cwd` is set, stat it. Not a directory (or NotFound) → `ProviderWorkspaceMissingError` (3683–3695). Other stat errors count as present.
  2. If an entry is live, `releaseForLinkedEnvironments(live)` may release it (3698).
  3. **Reuse** (3705–3723): driver check; if the thread is not attached and the runtime does not support multiple provider threads → `ProviderSessionOpenError` "Provider … does not support attaching multiple app threads to one session."; if not attached, `agentScope.clear(threadId)`; `ensureThreadAttached`; `touchActivity`; return `existing.exposedRuntime`.
  4. **New** (3725–3887):
     - look up the adapter, check the driver, read linked environments;
     - `prepareMcpSession(threadId, instanceId)`;
     - `Scope.fork(sessionScopes)`; if port discovery exists, `trackAgent()` with a scope finalizer (3741–3745);
     - make the `sessionClosed` deferred and add `Deferred.done` as a scope finalizer *before* the adapter adds its own, so it runs after them (3746–3748);
     - `agentScope.clear(threadId)`;
     - `installationGate.execute(instanceId, adapter.openSession({threadId, providerSessionId, modelSelection, runtimePolicy, promptSuggestions, resumeFromSession?, initialNativeThreadId?, initialProviderItemIdentityVersion?}))` in the session scope; on error drop the MCP reservation, clear the MCP session if the credential was newly issued, and close the scope within 30 s (3776–3790);
     - build the entry (3808–3831) with `openGeneration` = incremented global counter;
     - publish the entry and `latestOpenGeneration[key]` in one `Ref.update` (3834–3839); drop the reservation;
     - under `threadCommands.withLock(threadId)`: if the thread is deleted → error "Thread … was deleted while its session opened."; else write `provider-session.attached` (3843–3863). On any error release the entry: interrupt-only → `manual_shutdown` "The provider session start was interrupted."; otherwise `runtime_error` "Failed to persist the provider-session attachment." (3866–3880);
     - `startEventPump`; `releaseWhenRetired` if the adapter has `retired`; `scheduleIdleRelease`; return `exposedRuntime`.

### 2.2 Sharing one session across threads

`attachedThreadIds` is a set. Sharing is allowed only when `runtime.providerSession.capabilities.sessions.supportsMultipleProviderThreadsPerSession` (3817–3819). Each thread has its own MCP credential id (`mcpCredentialIdByThread`), load key and linked-environments flag. Session status updates are written once per attached thread (1072, 3193). `otherWorkingThreads` (3979) lists other attached threads that have a run in `WORKING_RUN_STATUSES` or pending background tasks on the thread shell; an unreadable thread counts as working (3995).

### 2.3 Runtime decoration (`decorateRuntime`, 2892–3175)

- `providerSession` is a getter (Pi replaces its snapshot).
- `subscribeEvents` / `events` come from `makeEventSubscription`, not from the adapter directly.
- `ensureThread`: attach, then native load, then `markProviderThreadLoaded`.
- `resumeThread`: if no app thread id, pass through. Otherwise attach → `holdThreadLoaded` → `unloadForLinkedEnvironments` → if the load key matches, skip the adapter call; else native resume → mark loaded.
- `forkThread`: attach the *target* thread, native fork, mark loaded.
- `startTurn`, `resumeTurn`, `compactThread`: wrapped by `busyTurn` (2911–2983): attach → `holdThreadLoaded` → `acquireUseRelease(markBusy, run, onFailure)`. If `markBusy` returns false the start fails with `ProviderAdapterTurnStartError` "The provider session was released while the turn started." If the start fails, `markIdle` and `forgetProviderThreadLoaded` run (a failed start can leave the native thread gone). A successful start stays busy until `turn.terminal`. `startTurn` reads `agentFeedbackMode` per turn and passes it in.
- `steerTurn`, `respondToRuntimeRequest`: touch activity, then call through.
- `interruptTurn`: touch activity, then call with a 15 s timeout that fails with `ProviderAdapterInterruptTimeoutError`.

### 2.4 Idle out and pinning

- Busy turns block the idle timer. `markIdle` happens when the pump sees `turn.terminal` (3458–3463) or a start fails.
- Every other provider event re-arms the idle timer with `providerActivity: true`, which resets the pin budget — except a `provider_session.updated` whose status did not change (metadata only), which does nothing (3448–3466).
- `releaseIfStillIdle` (1867):
  1. skip if the entry is gone, busy, or the generation is stale;
  2. capture the runtime, probe `hasPendingBackgroundWork` (failure → false);
  3. `runtimeProcessBound` = pending work and `backgroundTasksEndWithProcess === true`;
  4. if not process-bound, check for a listening agent dev server via the port scanner;
  5. also pending if any idle-unload thread is a delegated child `awaiting_delivery`;
  6. if pending: keep pinning while process-bound (dev server counts) or the pin is younger than `maxIdlePinMs`; store `pinnedSinceMs` atomically only if the entry is unchanged; sleep `idleTimeoutFor(runtime)` and recurse *on the same fiber* (comment 1936: re-scheduling would interrupt itself and deadlock); otherwise log "pin expired";
  7. archive delivered children via `unloadIdleThread(archiveOnly: true)`;
  8. `releaseEntry(idle_timeout, cancelIdleFiber: false, onlyIfIdleGeneration)`.

### 2.5 Per-thread unload and detach

- `holdThreadLoaded` (2353) runs before a resume or turn; only for shared runtimes with `unloadThread` and a native thread ref. It bumps the thread's unload generation and cancels the pending unload fiber.
- `scheduleThreadUnload` (2382), from `markIdle`: if no busy turn on that provider thread, fork `sleep(idleTimeout)` then `unloadIdleThread`.
- `unloadIdleThread` (2515), under the attachment lock:
  - skip if entry gone, generation stale, no `unloadThread`, thread not attached, or busy;
  - pending background work for the thread or a listening dev server → retry after the idle timeout (sleep outside the lock, 2683–2686);
  - delegated child `awaiting_delivery` → retry; `ready` → archive while unloading; with `archiveOnly`, skip if nothing to archive;
  - atomically remove the pending unload and clear the load key if it is the thread's current load;
  - `unloadThread({providerThread, archive})` with a 10 s timeout; if the archive fails, retry once without archiving;
  - if it unloaded the current load, the runtime is shared, the thread has no other load or pending unload → remove the thread from `attachedThreadIds` and write `provider-session.detached` (2622–2647) — so a shared process does not write each session update to every thread it ever ran;
  - after an unload (not `archiveOnly`), unload native threads of other unattached app threads (`keepWithPendingWork: true`) outside the lock (2662–2681).
- `detach` (4001):
  1. shared runtime: read the thread's provider threads and turns; interrupt each running turn (concurrency 1, failures logged);
  2. if `handoffProviderThread` has a native ref: under the attachment lock, `unloadThread({providerThread, awaitClosed: true})` with a 10 s timeout, before removing the attachment ("keep the source attached until it confirms release");
  3. atomically and uninterruptibly remove the attachment, load key, linked flag, the thread's idle unloads, and (if `revokeMcpCredential`) its credential id; revoke the gateway credential unless a replacement or reservation holds it (4077–4141);
  4. cancel the removed unload fibers; if `revokeMcpCredential`, `clearMcpSession(threadId)`;
  5. exclusive runtime with no threads left → `releaseEntry(manual_shutdown, detachedThreadId)`; shared → `unloadUnattachedProviderThreads` (excluding the handoff thread, `keepWithPendingWork` when handing off); then `scheduleIdleRelease`.
- `releaseUnlessBusy` (3958): `releaseEntry` with `keepIfBusyOtherThan` and optional `keepIf`. Released is decided by whether the entry's *scope* changed, not by presence (a replacement may reuse the id). If kept, the idle timer is re-armed because the stopped turn's `markIdle` may never arrive (3975).

### 2.6 Release (`releaseEntry`, 1743)

`acquireUseRelease`:

1. **Acquire** — `removeLiveEntry` (1645) under the entry's `requestEventPermit`: evaluate `keepIf`, then atomically:
   - entry changed under the same key → retry from the start;
   - `onlyIfIdleGeneration` set and the entry is busy or the generation moved → keep;
   - `keepIf` true, or busy turns other than the caller's own → keep; when `keepIfBusyOtherThan` is given, the kept entry drops the caller's own busy turns (1678–1687);
   - otherwise remove. Returns the entry and `releasedAt`.
2. **Use**:
   - `readReleasedProviderThreads` before subscribers fail (a run's consumer may end that work first);
   - cancel the idle fiber unless `cancelIdleFiber === false`;
   - `afterDrain` = tool-call and subagent clean-up again, because queued events can persist more tool calls after the scan;
   - subscribers: `gracefulSubscribers` → end; `server_shutdown` → interrupt; otherwise fail with detail or `Provider session released: <reason>.`, carrying `eventStreamCause` and `detachedThreadId`;
   - `closeScopeWithin(scope, 30 s)`;
   - `writeReleaseRecords`; on failure start `retryReleaseRecords` and fail; if the scope close failed, fail with its cause.
3. **Release** — revoke each recorded `mcpCredentialIdByThread` unless reserved or held by another live entry (1831–1853).

Release status payload (1044–1085): the runtime's provider session minus `startupPhase`/`startupPhaseThreadId`, `status` = `error` for `runtime_error` else `stopped`, `extensionStatuses: []` if present, `lastError` = detail or "Provider runtime failed." for `runtime_error`, else null. Written with `onlyIf: latestOpenGeneration[key] === entry.openGeneration`, evaluated in the transaction; then that map entry is cleared in one step if it still matches.

Runtime-request release (1097–1214): for each released thread, pending requests whose capability is `live` on this session and `createdAt ≤ releasedAt`, excluding `user_input` requests on `server_shutdown` (shutdown reconciliation decides those). Each gets `runtime-request.updated` (status `cancelled` or `expired`, `responseCapability: not_resumable` with reason "Provider session failed before…" or "…was closed before this runtime request was resolved.", `resolvedAt`), plus its node (`failed` for `runtime_error`, else `cancelled`) and its approval/user-input turn item (same status).

Note: for `idle_timeout` the request becomes `expired` and node/item `cancelled`.

### 2.7 Event pump (`startEventPump`, 3388) and provider process exit

Per event, in order:
- after a shutdown signal, drop everything;
- `command_output.delta` → `commandOutput.append`, bypassing persistence and subscribers;
- `background_work.lost` → `writeReleasedWorkNote` (query process exited under a live session);
- `prompt_suggestion.updated` → store (most recent 256 threads);
- retry-stall tracking may rewrite the event (section 4);
- `command_execution` item becoming inactive → `commandOutput.finish`;
- activity: `turn.terminal` → `markIdle(providerThreadId, runOrdinal)`; metadata-only session update → nothing; else `touchActivity(providerActivity)`;
- arm or clear the retry-stall timer;
- `provider_session.updated` → `persistProviderSessionUpdate`;
- `provider_thread.updated` with status `error` → forget that thread's load key;
- session-scoped artifact (413–437) → if the runtime is still current (and, for provider threads and command executions, the thread is attached), `providerEventIngestor.ingestNormalized` under `requestEventPermit`; not published to subscribers;
- otherwise publish to subscribers.

The stream is `interruptWhen(sessionClosed)` because several adapters never end their streams (3393). On exit (3539–3581), unless shut down or the runtime was replaced:
- provider reported `stopped` and the stream ended cleanly → `releaseEntry(manual_shutdown, gracefulSubscribers: true)`;
- otherwise cause = the failure, or (for a clean end or interrupt-only) `ProviderAdapterEventStreamError` "Provider event stream ended unexpectedly." with `raisedByT3: true`; log it; `releaseEntry(runtime_error, detail = makeProviderFailure({cause}).message, eventStreamCause = cause)`.

### 2.8 MCP credential (`prepareMcpSession`, 749–876)

- `configureMcp === false` → clear and return no credential.
- Otherwise under the per-thread lock: compute access; capabilities always `orchestration`, `worktree`, `pull-requests`, `issues`, plus `preview` (browser), `device`, `background-wait` (if the adapter supports it); determine whether the thread is a subagent.
- Existing credential is reused when it resolves to the same thread and instance, the same `preview` and `device` capabilities, the same `background-wait` (skipped if the capability read failed), and the same subagent flag (800–811). Tools are re-read and re-routed through the gateway on every prepare. The credential is reserved before validation and the reservation dropped on interrupt.
- Otherwise: revoke the thread's credentials and forget gateway routes (uninterruptible), issue a new one, `mcpSessions.set` with tools and a `hasPendingWake` check (`delegatedTaskWillWake`), reserve it.

### 2.9 Persisted versus in memory

- Persisted: `provider-session.attached`/`.updated`/`.detached`; runtime-request/node/turn-item release statuses; roster updates; interrupted tool calls and subagents; `run.background-work-cancelled` and the continuation effect; session-scoped artifacts via the ingestor.
- Memory only (`LiveSessionEntry`, 351–375): `attachedThreadIds`, `loadedProviderThreadKeyByThread`, `openedWithLinkedEnvironments`, `linkedEnvironmentsByThread`, `mcpCredentialIdByThread`, `supportsMultipleProviderThreads`, `runtime`, `exposedRuntime`, `eventSubscribers`, `requestEventPermit` (Semaphore 1), `scope`, `openGeneration`, `idleGeneration`, `busyTurns`, `idleFiber`, `pinnedSinceMs`, `idleThreadUnloads`. Also MCP reservations, `latestOpenGeneration`, retry-stall maps, prompt suggestions.

### 2.10 Shutdown

SIGINT/SIGTERM set a flag; the pump then drops all events (649–664, 3396) so restart recovery owns the state. The layer finalizer runs `shutdown`: `releaseEntry(server_shutdown)` for every entry with unbounded concurrency, then closes the parent session scope within 30 s (3616–3640). Subscribers are interrupted, not failed, so runs are left to restart recovery (947–949). The comment at 3615 says shutdown must fit the launcher's 5 s deadline with up to 15 sessions; the per-scope close bound is 30 s.

### 2.11 The 7 direct write sites in PSM

| # | Line | Call | Events | Guard |
|---|---|---|---|---|
| 1 | 1008 | `eventSink.write` (in `writeProviderSessionEvents`) | `provider-session.attached` / `.updated` | optional `onlyIf`. Used by open (3856, inside `threadCommands.withLock` after a deleted-thread check), attach (2209), session update (3193, runtime-current check done *before* the write), release (1072, `onlyIf` latest open generation, checked in the transaction) |
| 2 | 1021 | `eventSink.write` | `provider-session.detached` (idle) | none; written after the in-memory detach |
| 3 | 1212 | `eventSink.write` | `runtime-request.updated`, `node.updated`, `turn-item.updated` | none in the sink; runs under `requestEventPermit`; filtered by `createdAt ≤ releasedAt` and the shutdown `user_input` exclusion |
| 4 | 1307 | `eventSink.writeIfProviderThreadUnchanged` | `provider-thread.updated` (roster) | expected = stored provider thread; up to 3 attempts, then a warning |
| 5 | 1388 | `eventSink.writeIfTurnItemUnchanged` | `node.updated` (if active) + `turn-item.updated` → interrupted | expected = stored item; one write per item; up to 3 passes re-reading the cut-off set |
| 6 | 1478 | `eventSink.writeIfSubagentUnchanged` | `endOrphanedNativeSubagent` events + `endRunlessRootTurns` in the child thread | expected = stored subagent; up to 3 passes |
| 7 | 1560 | `eventSink.writeWithEffects` | `run.background-work-cancelled` + effect `provider-runtime.continue` (`cause: "provider_exit"`) | none; deterministic ids: effect `effect:restart-continuation:<runId>`, command `command:provider-exit-continuation:<runId>` |

Plus the ingestor call for session-scoped artifacts at 3510–3528.

---

## 3. Run execution lifecycle (RES `startRootRun`)

### 3.1 Steps in order

1. **Set-up** (1128–1165): analytics origin; `refreshAfterTurn = Effect.cached(finalizationObserver.refreshAfterTurn(projectId))` (startup failure and stream shutdown can report the same attempt); `failedProviderTurnId` = `attempt.providerTurnId` or `idAllocator.derive.providerTurn({driver, nativeTurnId: "failed:<attemptId>"})`; `makeFailedTerminalEvent(failure, failureItemOrdinal)` builds a `turn.terminal` with status `failed`, `threadDisposition: "reusable"`.
2. **Preparation** (1166–1224): read `responseStreamingMode` from resolved project settings; await `input.baseline` or `captureRunBaseline`; if `shouldStartProviderTurn` is false return null (nothing written). Non-interrupt failure → log, `writeFinalRunEvents` with failure message "Run preparation failed.", class `unknown`, item ordinal `providerTurnOrdinal*100 + 1`, `writeIfRunCurrent {activeAttemptId: attemptId, expectedStatus: "running"}`.
3. **Per-run state** (1228–1311): `terminalEvent`, `latestTurnItemOrdinal` (starts at `providerTurnOrdinal*100`), `latestProviderThread`, `latestRootProviderTurn`, `firstRootProviderTurnId`, `rootTerminalSeen`, `rootRunFinalized`, `providerThreadOwnerLost`, `pendingBackgroundProviderTurns`, `activeChildProviderTurns`, `activeChildSubagents`, `activeBackgroundTurnItems` (seeded with inherited items), `openRunOwnedSubagents`, `openRootToolCalls`, `rootSnapshotPendingWork`, `childSnapshotPendingWork`, `rootTurnOwnershipChecked`, `assistantStreaming = makeAssistantStreamingFilter(mode)`, `idleFlushClosed`. `turnAnalytics.runStarted` when `attempt.reason === "initial"`.
4. **Subscribe** (1257–1260): `session.subscribeEvents` (or `session.events`). This happens *before* the turn is started (2367). Then load inherited background items (failure closes the subscription), build routing state, `previewAgentActivity.begin(threadId)` (1728).
5. **Fork the consumer** (2036–2284, `Effect.forkDetach`).
6. **MCP keep-alive** (2289–2295): `McpSessionRegistry.touchActiveMcpThread(threadId)`.
7. **App context and turn input** (2296–2321): `appThread, threadId, runId, runOrdinal, providerTurnOrdinal, nativeThreadHasTurns?, restartContinuationOfRunId?, attemptId, rootNodeId, providerThread, message, modelSelection, runtimePolicy, appContext?`.
8. **Recheck ownership** (2324–2331) after the context read, because ingestion can settle the run meanwhile. False → interrupt the consumer and return. A failed read fails the start below with class `unknown`.
9. **Choose the call** (2333–2382): `resume === true` → `resumeTurn` (unsupported → `ProviderResumeUnsupportedError`); message text exactly `/compact` (trimmed, lowercase, no attachments) → `compactThread` (unsupported → `ProviderCompactionUnsupportedError`); else `startTurn`, and on error `recoverLostNativeSession(turnInput, error)` which, if it returns a thread, sets `latestProviderThread`.
10. **Start** (2383–2440): on success fork a fiber that awaits the consumer while touching the MCP credential every hour. On failure: log, interrupt the consumer, write a failed terminal at `latestItemOrdinal + 1` with class `unknown` if the ownership read failed, else `provider_error`, guarded by `writeIfRunCurrent` running.

### 3.2 Routing (`routeProviderEvent`, 407–598)

Returns `[accepted, newState]`:
- `provider_session.updated`: never.
- `app_thread.created`: own thread; or a subagent whose parent is owned and either the root turn has not ended or it is a workflow member of that parent → add to owned threads.
- `thread_model_selection.updated`: own thread.
- `provider_thread.updated`: owned provider thread or owned app thread → add.
- `provider_turn.updated`: root if `runAttemptId === attemptId`; also other owned provider threads, owned turns, owned child threads → add turn (root sets `rootProviderTurnId`).
- `node.updated`: own run, owned child thread, or a `todo_list`/`plan` node adopted by an active root turn (ACP plan ids are session-scoped) → add its provider thread.
- `subagent.updated`: a provider-native child moved to another run is removed from ownership (and its turns); otherwise own run or child thread; active provider-native coordinators of this run adopt their child thread while the root turn is open; workflow members are recorded.
- `message.updated`: own run or child thread. `steer.updated`: own run.
- `turn_item.updated`: own run, child thread, adopted plan items, or inherited background items (removed from the inherited map once settled).
- `plan.updated`: own run, child thread, or adopted.
- `runtime_request.updated`: child thread or owned provider turn.
- `background_work.updated`: owned provider turn.
- `background_work.lost`, `command_output.delta`, `prompt_suggestion.updated`: never (the session manager handles them).
- `turn.terminal`: only when `providerTurnId === rootProviderTurnId`; sets `rootTurnEnded`.

### 3.3 Consumer (2036–2284)

`eventSink.consumeProviderEvents(source, process, after, canBatch, {threadId, delegated: isDelegatedAppThread(appThread)})`. Signature in `apps/server/src/orchestration-v2/EventSink.ts:95–105`.

- **source**: provider events merged with `Stream.fromQueue(idleFlushTicks)`, `haltStrategy: "left"`.
- **process**: `idle_flush` → `flushIdleAssistantText(at)`; otherwise `ingestEvent(routeEvent(event))`.
  - `routeEvent` (1730): update routing; if a child moved away, prune open subagents/items/nodes/links, active child subagents and turns, pending background turns, child pending work, active background items.
  - `ingestEvent` (1924):
    - not accepted → return;
    - root `provider_turn.updated` → set `latestRootProviderTurn`;
    - `deliveredEvent = assistantStreaming.filter(event, now)`;
    - **first non-terminal root `provider_turn.updated`** with `shouldStartProviderTurn`: under `threadCommands.withLock(threadId)` run `ingestDelivered` and `shouldStartProviderTurn()` (failure → true) together; if not owned, fork `session.interruptTurn(startedRootTurn)` into the service scope (1953–1983). Stop plans under the same lock, so Stop either saw the turn or already settled the run;
    - else if delivered → `ingestDelivered`;
    - else a held streaming `assistant_message`/`reasoning` item → `turnItemPositions.allocate` once per item (1986–1998);
    - root `provider_thread.updated` with stored events → update `latestProviderThread` and `rootSnapshotPendingWork` (flag or roster); other provider threads update `childSnapshotPendingWork`;
    - items on the root provider turn → raise `latestTurnItemOrdinal`;
    - `turn.terminal` → set `terminalEvent`, `rootTerminalSeen`, call `finalizeRootRun`;
    - `background_work.updated` → pending set;
    - `trackChildLifecycle(event, delivered)`; `scheduleIdleFlush`.
  - `ingestDelivered` (1810): `providerEventIngestor.ingestNormalized({analyticsContext, providerSessionId, providerInstanceId, threadId, runId, nodeId, event})`. Analytics segment: `native_child` for other provider threads' turns, `continuation` for later root turns, else `attempt.reason`. For the root `provider_thread.updated`: before the root terminal, `writeIfRunCurrent {runId, activeAttemptId, expectedStatus: "running"}`; after it, `writeIfProviderThreadOwner {providerThreadId, runId, activeAttemptId, expectedLastRunOrdinal: run.ordinal}`. Zero stored events after the terminal → `providerThreadOwnerLost = true`.
- **after** (2047–2050): if agent turns settled, end preview activity; return `shouldStopProviderEventIngestion`:
  - `agentTurnsSettled` (1656): root terminal seen and (non-completed terminal without `childTurnsContinue`, or no pending background turns, no active child provider turns, no active child subagents);
  - non-completed terminal: stop unless it is `failed`, the owner is not lost, and `threadHasPendingBackgroundWork`;
  - completed: keep going while active background items or child pending work exist; stop if owner lost; else stop when `threadHasPendingBackgroundWork` is false (root snapshot flag, else the adapter's `hasPendingBackgroundWorkForThread`, failure → false).
- **canBatch** (2054–2065): false for idle flushes and after the root terminal; true for the first held snapshot of an item; else `!assistantStreaming.holds(event, now)`. A hint only.
- **Idle flush** (1872–1923): a `Queue.dropping(1)` wakes ingestion; `scheduleIdleFlush` arms one detached sleeping fiber for `assistantStreaming.nextIdleFlushAt()` unless closed or an earlier wake exists. `flushIdleAssistantText(wokeAt)` uses `now = max(clock, wokeAt)` (clock can read up to 1 ms early), drops held root-thread text after the root run settled, re-routes held events, and ingests them.
- **Clean end** (2071–2088): no terminal → `RunExecutionIngestError` wrapping `ProviderAdapterEventStreamError` "Provider event stream ended without a root terminal." (`raisedByT3: true`); else `finalizeRootRun(terminal)` (no-op if done).
- **Failure** (2092–2279), interrupt-only causes excluded:
  1. **Handoff**: cause is a stream error with `detachedThreadId === run.threadId` and the workspace moved → `finalizeRootRun(synthetic interrupted terminal, abandoned root turn as interrupted if still open)`; on success `endWorkLostAfterRootRun` and return.
  2. log; `runtimeLost` = stream error not `raisedByT3`.
  3. run already finalised → if `runtimeLost`, `endWorkLostAfterRootRun`; return.
  4. if the root turn is still running: `session.interruptTurn({providerThread, providerTurnId: rootProviderTurnId, requestRuntimeRestart: true})`; on success the abandoned turn is the latest root turn (as-is if terminal, else `interrupted` with `completedAt`); on failure null (the stored turn stays running so the next start retries).
  5. dropped prompt → load handoffs; `runtimeLost` → load lost root tool calls (failure → []).
  6. `writeFinalRunEvents` with a failed terminal at `latestItemOrdinal + 1`, message `knownProviderFailureMessage(squashed) ?? userFacingDatabaseErrorMessage(squashed)`, class `unknown`, `promptDropped` if applicable, `writeIfRunCurrent` running; retried forever (section 4), forked into the service scope and joined.
- **Ensuring**: `endPreviewActivity`, `eventSubscription.close`, `closeIdleFlush`.

### 3.4 Finalisation

`finalizeRootRun` (1317): no-op once `rootRunFinalized`. If the terminal is `interrupted` and the workspace was handed off, first try writing it as `completed` with `unlessInterruptRequested: true`; if refused (or not handed off), write the real terminal. With `shouldFinalizeRun` the write uses `writeIfRunCurrent {activeAttemptId, expectedStatus: "running", unlessInterruptRequested: settledTerminal !== terminal}`. `failureItemPersisted` = terminal is `failed` (the provider already wrote it). After a non-continuing interrupted/failed/cancelled terminal, clear open subagents and close idle flush. Set `rootRunFinalized`.

`writeFinalRunEvents` (739):
- If `shouldFinalizeRun()` is false: write only (a) an interrupt-result item if interrupted and `hasUnpairedRunInterruptRequest`, and (b) restored handoffs if the prompt was dropped; `writeWithEffects` with no effects; return false.
- Interrupt reason: `loadRunInterruptReason()` overrides `terminal.reason`.
- Subagent cascade only when the subagent terminal is interrupted/failed/cancelled, children do not continue, and something is open.
- **Final batch order** (885–1048):
  1. cascaded subagent / node / subagent-item / child-item terminals;
  2. lost tool calls → `interrupted`;
  3. `provider-turn.updated` with the abandoned root turn (if any);
  4. `run-attempt.updated` (attempt with terminal status and `completedAt`);
  5. if interrupted: interrupt-result `turn-item.updated` (`makeInterruptResultTurnItem`);
  6. if completed with a reason: `system_notice` item, id `derive.runSignalTurnItem({runId, signal: PROVIDER_STOP_REASON_SIGNAL})`, ordinal `run.ordinal*100 + 98`, title "Stopped by the provider", level warning;
  7. if failed and not already persisted: failure item (`makeProviderFailureTurnItem`, id = `terminal.failureItemId` if given, ordinal `terminal.failureItemOrdinal`);
  8. `run.updated` (run without `delegatedCompletion`, status, `completedAt`);
  9. root `node.updated` (status, `completedAt`, `checkpointScopeId`);
  10. `provider-thread.updated` (`broken` → `error`, else `idle`);
  11. restored `context-handoff.updated` events.
- **Effect**: for completed/interrupted/cancelled, `checkpoint.capture` with id `effect:checkpoint.capture:<runId>`, command id `command:effect:checkpoint.capture:<runId>`, request `{type: "checkpoint.capture", runId, scopeId}`.
- Commit: with `writeIfRunCurrent` → `eventSink.writeIfRunCurrent({threadId, runId, activeAttemptId, expectedStatus, unlessInterruptRequested?: {requestId: derive.runSignalTurnItem({runId, signal: "interrupt-request"}), resultId: …"interrupt-result"}, events, effects})`; not committed → write only restored handoffs and return false. Without it → `writeWithEffects`. Then `turnAnalytics.runSettled({…, childrenRunning})` and `refreshAfterTurn`.

### 3.5 Work lost with the runtime (`endWorkLostAfterRootRun`, 1435)

Loads stored unsettled rows via `loadUnsettledWork` for the run's thread and tracked child threads (only rows the run still tracks as open). Each subagent → cascade as `failed` → `writeIfSubagentUnchanged`. Each open root tool call → `interrupted` → `writeIfTurnItemUnchanged`. Then clears tracking. Non-interrupt failures are logged.

### 3.6 Steer, Stop and interrupt

RES does not steer or stop. Interleaving with Stop relies on: storing the first root turn and rechecking ownership under the thread lock (1955); the `writeIfRunCurrent`/`unlessInterruptRequested` gates; `loadRunInterruptReason`; and the 15 s bounded `interruptTurn` from PSM. Capacity or usage-limit handling does not appear in either file.

### 3.7 The 7 direct write sites in RES

| # | Line | Call | Guard |
|---|---|---|---|
| 1 | 823 | `writeWithEffects` early events (interrupt result, handoffs) | none (only when `shouldFinalizeRun` is false) |
| 2 | 1051 | `writeIfRunCurrent` final batch + checkpoint effect | attempt id, status `running`, optional `unlessInterruptRequested` |
| 3 | 1075 | `writeWithEffects` restored handoffs after a refusal | none |
| 4 | 1084 | `writeWithEffects` final batch | none (no `shouldFinalizeRun` supplied) |
| 5 | 1479 | `writeIfSubagentUnchanged` | stored subagent unchanged |
| 6 | 1483 | `writeIfTurnItemUnchanged` | stored item unchanged |
| 7 | 2037 | `consumeProviderEvents` (batched commits) | guards passed through the ingestor (`writeIfRunCurrent` / `writeIfProviderThreadOwner`) |

Also `turnItemPositions.allocate` (1992) for held text.

---

## 4. Timers, timeouts, limits

**PSM**

| Name / place | Value | Purpose |
|---|---|---|
| `DEFAULT_IDLE_TIMEOUT_MS` (97) | 2 min | idle release for runtimes that can resume (`canResumeAfterRestart`, else `supportsNativeResume`) |
| `NO_RESUME_IDLE_TIMEOUT_MS` (99) | 30 min | runtimes that cannot resume (they come back as a summary) |
| `idleTimeoutFor` (678) | `max(1, option ?? above)` | also the per-thread unload delay, pin recheck and unload retry interval |
| `DEFAULT_MAX_IDLE_PIN_MS` (100) | 4 h | cap on pins the process would survive |
| `RELEASE_SCOPE_CLOSE_TIMEOUT_MS` (101) | 30 s | session-scope close bound |
| `PROVIDER_INTERRUPT_TIMEOUT_MS` (103, exported) | 15 s | `interruptTurn` bound (adapters have 10 s fallbacks) |
| `UNLOAD_THREAD_TIMEOUT_MS` (119) | 10 s | `unloadThread` bound |
| `PROVIDER_RETRY_STALL_TIMEOUT` (121) | 15 min + `retry.retryDelayMs` | provider-announced retry stall window |
| `MAX_PROMPT_SUGGESTIONS` (129) | 256 | |
| release-record retry (1617–1626) | 1 s initial delay; exponential from 1 s, capped 30 s; unbounded | |
| roster write (1298) | 3 attempts | |
| tool-call / subagent clean-up (1358, 1435) | 3 passes | |
| shutdown comment (3615) | 5 s launcher deadline, up to 15 sessions | |

Retry-stall watchdog (3211–3386): a running `error` item with `retry` arms a timer per provider turn. The timer sleeps the window and re-sleeps while any `turn_item`/`message`/`node`/`plan` event arrived on the retry's thread. On a stall, it marks the turn stalled and calls `interruptTurn` (timeout logged). The resulting `provider_turn.updated` or `turn.terminal` with status interrupted/cancelled is rewritten to `failed`; the terminal carries the stalled item's ordinal and id, `failure` with `retryable: false`, `retry`, `retryStartedAt`. A settled retry item or a terminal clears the timer.

**RES**

| Place | Value | Purpose |
|---|---|---|
| 2262–2273 | exponential from 1 s, capped 30 s, unbounded; warning at most every 10 min | final-write retry on ingestion failure |
| 2388 | every 1 h | MCP credential keep-alive while the consumer runs |
| 1872 | `Queue.dropping(1)` | idle-flush wake channel |
| ordinals | start `providerTurnOrdinal*100`; failures `latest + 1`; preparation failure `providerTurnOrdinal*100 + 1`; stop notice `run.ordinal*100 + 98`; baseline `max(0, run.ordinal - 1)` | |

The streaming throttle values (400 ms / 800 ms) live in `apps/server/src/orchestration-v2/assistantStreaming.ts`, not read here.

---

## 5. Entanglement of optional features

| Feature | Where | Core-only port |
|---|---|---|
| Subagents / delegation | RES 228–341, 437–458, 493–542, 1509–1655, 1736–1806, 837–855, `childTurnsContinue`, 1435–1507; PSM 138–159, 1403–1488, 2416–2443, 1900–1907, 2555–2561 | clean: root-only routing, cascade becomes a no-op |
| Forks | PSM 3085–3113 | clean |
| MCP session config | PSM 505–898, 2184–2203, credential maps, 1831–1853, 4065–4150; RES 2289–2295, 2388 | clean if no tools are exposed; otherwise port reuse rules (800–811) and reservations |
| Linked environments, gateway | PSM 641–647, 711–748, 2691–2830, 3698 | clean |
| Usage-limit recovery | not in these files | — |
| Continuation after provider exit | PSM 1490–1562, 3402–3420 | clean; lost background work is then only interrupted |
| Restart continuation | RES 1240–1242, 2309–2313 | clean |
| Preview / port scanning | PSM 545–551, 3741–3745, dev-server pins; RES 1728, 2048 | clean, but without the pin an agent's dev server dies when the session idles out |
| Pull requests | RES 1135–1145 | clean |
| Background work | RES 1293–1306, 1681–1722; PSM 1219–1331 | partly entangled with the stop decision; core can stop at the root terminal |
| Prompt suggestions, agent feedback, analytics, app context, compaction, resume, retry-stall watchdog, `releaseWhenRetired` | various | clean (consider keeping the watchdog) |

---

## 6. Invariants and traps

- Subscribe before starting the turn (1257 vs 2367).
- Recheck ownership after the app-context read (2322–2331).
- Store the first root turn and recheck ownership under the thread command lock; interrupt the turn if Stop won (1955–1983).
- Final events and the checkpoint effect are gated together (1343–1349). The handoff "completed" rewrite yields to a stored Stop (1375–1382).
- Interrupt means server shutdown, left to restart recovery; any other failure fails the run; a clean end without a terminal is a failure (947–949, 2074–2093, 3556–3567).
- `raisedByT3` distinguishes a runtime that is gone from a T3-initiated release (2144–2149).
- `delegatedCompletion` is stripped from the run snapshot (858). `refreshAfterTurn` is cached (1134).
- The final-write retry is forked into the service scope so cancelling the consumer cannot stop it (2274–2277).
- Idle flush: `now = max(clock, wokeAt)`; never reopen items after settlement (1305–1311, 1905–1914).
- Owner loss: a root provider-thread update storing nothing after the terminal marks the owner lost; open background items still hold the stream because `turn_item.updated` writes are not ownership-gated (1710–1716, 1864).
- Release vs reopen: only the latest open records a release, checked in the transaction (1065–1084); compare by scope, not presence (3971).
- `removeLiveEntry` under the request permit so runless requests being persisted land before the cut-off (1642–1644, 2800).
- A failed start forgets the load key (2970–2979); an `error` provider thread forgets it too (3476–3494).
- `markBusy` refuses on a released/replaced entry (2947–2961).
- `releaseUnlessBusy` re-arms idle (3975); kept entries drop the caller's own busy turns (1678–1687).
- Pin recheck on the same fiber, to avoid self-deadlock (1936).
- Pump `interruptWhen(sessionClosed)`; `sessionClosed` finalizer ordered after the adapter's (3393, 3746).
- `command_output.delta` bypasses persistence (3397).
- Attachment persisted under the thread command lock to race thread deletion (3841–3855).
- Subscriber clean-up forked detached so a run's failure is not queued behind release clean-up (2871–2877).
- Credential races: reserve before validating, drop on interrupt, never revoke a credential a replacement holds (787–799, 1837–1848, 2201–2203, 4123–4132).
- Unreadable thread counts as working (3995); failed pending-work probe keeps a thread loaded in the linked-environments paths (2717–2725, 2793–2798).
- Release reads lost provider threads before subscribers fail, and re-runs tool-call/subagent clean-up after drain (1242, 1774–1782).

---

## 7. Rust implementation notes

- **Session manager state**: `Mutex<HashMap<SessionId, Entry>>` for short compare-and-swap updates only. Locks: keyed async mutex per session id (open, release-record retry); keyed async mutex per session id + thread id (attachment, unload); the Orchestrator's per-thread command lock (shared); a `Semaphore(1)` per entry (request events). Entries carry `open_generation` and `idle_generation`; timers are spawned tasks with `AbortHandle`s stored in the entry, and each checks its generation before acting.
- **Per session**: one pump task fanning out into an *unbounded, lossless* `mpsc` per subscriber (not `tokio::broadcast`, which drops), carrying `Event | Failure(cause) | End`, with a distinct interrupted outcome for shutdown. Also an idle task, per-thread unload tasks and retry-stall timers as children of the pump.
- **Per run**: one consumer task spawned before the start call, selecting over the provider channel and a capacity-1 idle-flush channel; the forever-retrying final write spawned onto a service-level `JoinSet`, not as a child of the consumer.
- **Must match exactly for replay**: routing ownership rules; the streaming throttle (whole-text snapshots, held-position reservation); final batch order and ordinal arithmetic; deterministic ids (`effect:checkpoint.capture:<runId>`, `command:effect:checkpoint.capture:<runId>`, `effect:restart-continuation:<runId>`, `command:provider-exit-continuation:<runId>`, failed turn from `failed:<attemptId>`, run-signal item ids for `interrupt-request`, `interrupt-result` and the stop reason); release mappings (`runtime_error` → session `error`, request `expired`, node/item `failed`; `manual_shutdown`/`server_shutdown` → `stopped`, `cancelled`, `cancelled`; `idle_timeout` → `stopped`, `expired`, `cancelled`); `lastError` as the bounded failure message; `broken` → `error` else `idle`; stalled-retry rewrite to `failed`; guard semantics that return "not committed" rather than an error.

---

## Coverage

Read in full, in consecutive chunks: `apps/server/src/orchestration-v2/ProviderSessionManager.ts` lines 1–4229 and `apps/server/src/orchestration-v2/RunExecutionService.ts` lines 1–2444. Outside those, only `apps/server/src/orchestration-v2/EventSink.ts` lines 95–135 (the `consumeProviderEvents`, `write` and start of `writeWithEffects` signatures). Not opened: `packages/provider-core/src/server/ProviderAdapter.ts`, `packages/contracts/src/orchestrationV2.ts`, `assistantStreaming.ts`, `ProviderEventIngestor.ts`, `RestartBackgroundNote.ts`, `runInterruptResult.ts`, `subagentProjection`; statements about them come only from how these two files call them.
