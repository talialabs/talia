> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 75/139 (53%) of cited lines unchanged, 31% churn in cited files ([drift table](drift.md)). Not yet corrected.

# What the web client calls, and the server side of the socket
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: apps/server/src/ws.ts (full); packages/client-runtime/src/rpc/{client,session,clientGroup}.ts (full); packages/contracts/src/orchestrationV2ShellWire.ts and orchestrationV2IdTable.ts (full); packages/shared/src/socketFrameParts.ts (full); apps/server/src/{rpcInitialItems,socketHeartbeat}.ts and orchestration-v2/ThreadViewers.ts (full); apps/web/src/routes/__root.tsx and apps/web/src/connection/runtime.ts (full); partial reads of ShellStream.ts, ThreadStream.ts, OutputProtocol.ts, RpcAuthorization.ts, contracts orchestrationV2.ts / server.ts / environment.ts / auth.ts / settings.ts / environmentHttp.ts, client-runtime state/shell.ts, shellSnapshotHttp.ts, serverConfigProjection.ts, state/server.ts, state/threads.ts, connection/resolver.ts, compatibility.ts, supervisor.ts, apps/web primary auth.ts and target.ts; grep-level call-site maps elsewhere. Exact ranges are listed under "Coverage" at the end.
- Pass: second pass (web component trees and the thread client reducer were not read)

Paths are relative to the upstream repo root. Anything not confirmed by reading code is marked **inferred**.

Notation used throughout: **S** = stream RPC, **U** = unary RPC. A call is unconditional unless a gate is named.

---

## 0. Transport basics

- **Framing.** The socket carries Effect RPC JSON frames: `Request`, `Chunk`, `Exit`, `Ack`, `Interrupt`, `Ping`, `Pong`, `Defect`.
- **Unknown method.** Effect's RpcServer answers an unknown tag with a per-request `Exit` of `Exit.die("Unknown request tag: X")`.
  - Confirmed for the installed effect 4.2.0 (`RpcServer.ts:1054`) and recorded from it: `{"_tag":"Exit","requestId":id,"exit":{"_tag":"Failure","cause":[{"_tag":"Die","defect":"Unknown request tag: X"}]}}`.
- **Never send a socket-level Defect for a handler's failure.** A top-level `{"_tag":"Defect"}` frame makes the client run `clearEntries(Exit.die)` (RpcClient.ts:588), which fails every pending request on the socket.
  - The TS server avoids this with `disableFatalDefects: true` in `WS_RPC_SERVER_OPTIONS` (apps/server/src/ws.ts:4711-4715). The comment there reads: "Default socket-level Defect frames end every pending client request".
  - The option covers handler defects only. Upstream still answers a malformed frame, an unknown envelope `_tag` and an invalid request id with a socket-level Defect; note 11 lists them under "Checked against the running code".
- **Socket URL.** The client opens `/ws` with these query params:
  - `orchestrationProtocol=2`
  - `clientCapabilities=settingsSecretReferences,httpUsageLimitSources` (packages/client-runtime compatibility.ts)
  - `frameParts=1` and `ackWindow=4` (packages/client-runtime/src/rpc/session.ts:423-424)
- **Liveness (client side).**
  - The client sends `{"_tag":"Ping"}` only when the socket is idle. The default interval is 5s; the web app sets 10s (apps/web/src/connection/runtime.ts).
  - `PING_TIMEOUT` is 15s. Any inbound frame counts as liveness, including frame parts and Pongs (session.ts).
- **Frame splitting** (packages/shared/src/socketFrameParts.ts).
  - Frames over 48 KiB may be split into parts. Every part except the last is prefixed with `\u001e`. The client joins the parts and treats each one as a Pong for liveness.
  - Splitting is optional and only allowed when the `frameParts` query param is present.
  - `SOCKET_BYTE_WINDOWED_STREAMS` = `terminalAttach`, `terminalObserve`. The maximum ack window is 4.
- **Ack window (client side, session.ts).**
  - `effectiveAckWindow = resolveAckWindow(descriptor.capabilities.wsAckWindow)`. It defaults to 1 if the server does not advertise a window.
  - It is re-resolved from the first config snapshot's `environment.capabilities.wsAckWindow` (session.ts:689).
  - When the window is >1 the client batches Acks. `terminalAttach` and `terminalObserve` stay 1-for-1.
- **Client scope guard.** The client checks scopes before sending, using `RpcPermissionGuard` and `clientRpcRequiredScopes` (rpc/client.ts). The RPC group uses the `RpcScopeAuthorization` middleware (rpc/clientGroup.ts).
- **Shell decoding.** `subscribeShell` is decoded with `withCompactShellStreamItemWire(ShellStreamItemBase)` plus a decoded-shell reuse cache (rpc/clientGroup.ts).

---

## 1(a). Every call, by area

The client's atoms are lazy, so whether a call fires depends on which components mount. I did not read the component trees, so the trigger timing below is **inferred** unless a call site is given.

### Usage

- `server.getUsageSummary` delegates to `UsageService.readSummary` (`apps/server/src/ws.ts:3699`, `apps/server/src/usage/UsageService.ts:2350`). Claude/Codex/Pi/Muse read provider transcripts; other drivers can scan local stores or remote accounts. Neither the orchestration projection nor its token events supplies these totals. Reads require an enabled provider instance with `usageAccess: "allowed"`; unasked instances return access prompts instead.
- The Usage page saves answers through `server.updateSettings`, not a Usage RPC: it sends an empty `patch` and a `providerInstanceMutation` upsert with the client-visible instance and `usageAccess: "allowed"` or `"denied"`. For a built-in instance without a settings entry it sends only the driver and answer (`apps/web/src/components/usage/UsageAccessDialog.tsx:63`, `packages/contracts/src/providerInstance.ts:91`).
- `server.refreshUsageRates` delegates to `UsageService.refreshRates`. Rates use `userdata/usage-model-rates.json` (24-hour TTL, one-minute forced-refresh floor). `UsagePage.tsx` refreshes limits via `server.refreshProviders({ limitsOnly: true })`; the limits arrive on the config stream rather than in that call's reply.
- `UsageAccessDialog.tsx` saves consent with `server.updateSettings` using an empty `patch` and `providerInstanceMutation: { operation: "upsert", instanceId, instance }`. It echoes the instance from the client's settings with `usageAccess` set to `allowed` or `denied`. Price override writes patch `usagePriceOverrides` by model, with `null` deleting an entry (`packages/shared/src/serverSettings.ts:631`).

### Boot: HTTP

- **`GET /api/auth/session`** (U), unconditional, in apps/web/src/environments/primary/auth.ts.
  - With a pairing credential, the client first sends `POST /api/auth/browser-session` and then polls the session.
- **`GET /.well-known/t3/environment`** (U), unconditional. This is the environment descriptor.
  - The client checks that `environmentId` matches the target (packages/client-runtime/src/connection/resolver.ts).
  - It requires `orchestrationProtocolVersion === 2` (compatibility.ts). A missing value counts as 1, which is incompatible.
  - For the primary target without a bearer token, the client uses wsBaseUrl `/ws` with cookie auth (resolver.ts).
- **`GET /api/orchestration/shell`** (U, 20s timeout), in packages/client-runtime/src/state/shellSnapshotHttp.ts:30-164.
  - Query params: `omitIdleSubagents`, `omitOlderSettled`, `resumeFrom`, `compactShell=1`, `compactIds=1`.
  - Accepts either `{resumable:true}` or a snapshot.
  - It runs when the client is not resuming and not pipelining.
  - Pipelining requires the descriptor's `capabilities.shellThreadFamilies` to be defined, a direct route, and an openingSession (state/shell.ts).
  - An early HTTP load also happens when the descriptor names the shell flags.
- **`WS /ws?...`**, as described in section 0.
- Other HTTP routes exist in packages/contracts/src/environmentHttp.ts: thread snapshot, bounded and history routes, `/api/auth/websocket-ticket`, `/api/projects`, and others.

### Boot: RPC

- **`subscribeServerConfig`** (S), unconditional. Call site: client-runtime state/server.ts:869; consumed in session.ts:565-797. The subscribe input is built from the web options in runtime.ts:
  - `keybindingsOverridesOnly`, `sparseSettings`, `environmentThemes` (primary target)
  - `usageLimitSources`, `hostPressure`, `usageLimitsCommand`
  - `providerCatalogsOnDemand`, `providerCatalogDigests`, `providerStatusDeltas`, `modelCapabilityProfiles`
- **`serverProbe({})`** (U), unconditional, sent after the initial config arrives (session.ts). The client records `serverTime`.
- **`subscribeServerLifecycle`** (S), via `subscribeDynamicWithSession` (state/server.ts:1052/1443/1602/1921).
  - The `welcome` payload drives bootstrap navigation in EventRouter (apps/web/src/routes/__root.tsx, through `primaryServerWelcomeAtom`).
- **`subscribeAuthAccess`** (S), client-runtime state/auth.ts:163.
- **`serverReportClientActivity`** (U), client-runtime rpc/backgroundActivity.ts:512.
- **`subscribeResourceTelemetry`** (S) and **`subscribeVcsStatus`** (S), at backgroundActivity.ts:117/120 and apps/web/src/lib/backgroundActivityReporter.ts:174/177/532.
- **`serverGetConfig`** (U), connection/supervisor.ts:681-683. This call is gated and not part of normal boot:
  - It only runs after a "silent" HTTP origin check, when `lease.applyReportedEndpoints` is defined and the method exists.
  - It has a timeout, and every error is swallowed (`Effect.catchCause(() => Effect.succeedNone)`).
  - It reads only `directEndpoints`.

### Sidebar

- **`subscribeShell`** (S), unconditional (state/shell.ts:1143-1199).
  - The input always includes `{compactShell:true, compactIds:true, acceptShellDeltas:true, requestCompletionMarker:true}`.
  - It adds `omitIdleSubagents` when the config has `shellThreadFamilies`.
  - It adds `omitOlderSettled` when the config has both `shellOlderSettled` and `shellThreadFamilies`.
  - It adds `afterSequence` when resuming from cached rows or from an HTTP snapshot. Cached rows are used only if they are under 12h old and match the same serverVersion, databaseMigration and flags.
- **`getOlderSettledThreads`** (U), olderSettledThreads.ts:245/263. Gated by `shellOlderSettled` (**inferred**).
- **`searchThreads`** (U), olderSettledThreads.ts:407.
- **`getThreadTitles`** (U), apps/web/src/state/orchestration.ts:14.
- **`searchThreadStream`** (S) and **`getThreadFamily`** (U), client-runtime state/orchestration.ts:61-273. Gated by `threadFind` / `threadFindProgressive` / `shellThreadFamilies` (**inferred**).
  - On transport failure, `searchThreadStream` waits for the next session instead of retrying (rpc/client.ts).
- **`projectsMutate`** (U), `packages/client-runtime/src/operations/commands.ts:464–556`. The wire tag is `projects.mutate`. Adding a local folder sends `project.create` (`operations/projects.ts:461–476`); renaming sends `project.update` with the title; removing sends `project.delete` with `force:true` (`apps/web/src/components/settings/ProjectSettingsPanel.tsx:377–423,646–668`). The reply is the committed `Project` (including `deletedAt`), not `{sequence}` (`packages/contracts/src/rpc.ts:1796–1800`).
  - `ProjectMutation.ts` delegates to `ProjectService.ts`; that service sends `project.create`, `project.meta.update`, or `project.delete` to `ProjectCommands.ts`. The corresponding events are `project.created`, `project.meta-updated`, and `project.deleted`. `EventSink.ts:958–1026` records receipts by command id and commits the event and row together. Forced deletion commits individual `thread.delete` commands before the project event; the folder is not deleted (`ProjectService.ts:785–907`).

### Opening a thread

- **`subscribeThread`** (S), client-runtime state/threads.ts:1483. The input is built at 1589-1599:
  - Always sent: `requestCompletionMarker`, `acceptDedupedBodies`, `acceptCompactItemBodies`.
  - Sent by a client that can load history (it has an HTTP client and a history controller, `canLoadHistory`, `threads.ts:323`), which the web app always can: `acceptBoundedSnapshot`, `acceptDeferredWork`, `acceptCompactTurnItems`, `acceptCompactIds`, `acceptPrunedOffWindowMessages`. The flag behind them, `acceptsBoundedSocketSnapshots`, starts at `canLoadHistory` (`threads.ts:324`) and is only ever set to `true` afterwards (`threads.ts:1537`), so it does not depend on the HTTP bounded snapshot having succeeded.
  - `acceptDeferredTurns` with those, unless deferred turns were turned off for the thread (`deferTurnsDisabled`). `acceptTextDeltas` until the client has resynchronized `MAX_TEXT_DELTA_RESYNCS` times (`threads.ts:1580-1581`).
  - `afterSequence` when the client holds the thread and is not forced to take a snapshot (`canResume`, `threads.ts:1576`).
- **`getTurnItem`** (U), threads.ts:1346. It expands deferred or omitted bodies.
- **`getThreadProjection`** (U), commands.ts:431.
- HTTP bounded/history thread routes: `/bounded` is the cold open of a thread when the server does **not** set `threadSnapshotPagination`. With it set, the first open tries the socket alone (`socketOnly`, `packages/client-runtime/src/state/threads.ts:1500-1509`). `/history` is used whenever the client has an HTTP client and a history controller (`canLoadHistory`, `threads.ts:323`). That covers "Load earlier turns", the timeline's auto-load at the top, and a folded "Worked" row with deferred work (`view=work`, `threads.ts:1133-1134`). Seen against talia in a browser (`crates/talia-server/tests/upstream/browser-history.mjs`).

### Composing

- **Pickers and files** (client-runtime state/projectCommands.ts:105-253):
  - `projectsSearchEntries` (U, :153), used by the @-mention and file pickers.
  - `projectsListEntries` (U, :164).
  - `projectsReadFile` (U) and `projectsWriteFile` (U).
  - `projectsEnsureScratch` (U, :203).
- **`projectsSearchContents`** (U), apps/web/src/state/projects.ts:24.
- **Attachments**
  - The web upload queue prepares an upload with `attachments.createUploadUrl` (U) and posts raw bytes to the returned `/api/attachments/upload/<token>` URL. `attachmentUploads` enables the queue and `fileAttachments.maxUploadBytes` enables generic files (`apps/web/src/components/ChatView.tsx:1580`, `lib/attachmentUploadQueue.ts`, `packages/client-runtime/src/state/attachments.ts`). `attachments.delete` (U) discards pending uploads; `assets.createUrl` (U) mints the signed `/api/assets/<token>/<name>` URL used to render or download them. It also lets a draft verify its persisted upload.
  - `assets.persistChatAttachments` (U), commands.ts:449, is the inline-image RPC. It writes deterministic IDs based on the thread ID and SHA-256 of the JSON pair `[threadId, messageId:index:sha256(bytes)]`.
  - `apps/server/src/assets/AttachmentUpload.ts` signs upload URLs with the asset signing key for ten minutes. The RPC accepts GIF/JPEG/PNG/WebP images from 1 byte to 10 MiB and generic files from 1 byte to 50 MiB (`packages/contracts/src/assets.ts:110`, `chatAttachment.ts`). The HTTP POST uses the signed token, not a session cookie. It requires the signed size, uses a temporary `.part`, and permits only identical retries after publication. `attachmentStore.ts` keeps flat files under `attachments/`, sweeps pending files after 24 hours and `.part` files after an hour; startup and the first upload-URL request per 15-minute window trigger the sweep.
  - `orchestration-v2/ThreadMessageIntake.ts` claims pending attachments before dispatching and `AttachmentClaims.ts` copies them to new thread-prefixed IDs, keeping the pending source for retries. It rewrites composer context attachment IDs, enforces 100 attachments/80 MiB of images per message or question response, and removes unused claim copies after rejected or replayed commands. `ResourceCleanupService.ts` handles stored attachment cleanup through the orchestration outbox.
- **Slash commands and skills** come from `ServerProvider.slashCommands` and `skills` in the config; no call is made (**inferred**).
- **`subscribePromptSuggestion`** (S), server handler at ws.ts:3123. Client use is **inferred**.

### Turn streaming, approvals, questions, stop

- **`dispatchCommand`** (U), commands.ts:357/360. Returns `{sequence}`.
  - Turn start, approval responses, question answers and interrupt are all orchestration commands sent through this one method (**inferred** from the single dispatch path).
  - **Sending a message** (commands.ts:920-986) is `message.dispatch` with `dispatchMode` `start_immediately`, or `queue_after_active` when the caller asked to queue, plus `deliveryIntent` (the requested mode, `auto` by default, :984). The client never sends `steer_active` or `restart_active`: neither string occurs in packages/client-runtime/src or apps/web/src. The server resolves the intent (note 03).
  - **Stop.** The Stop button calls the interrupt operation with only a thread id (apps/web/src/components/ChatView.tsx:2227-2230). With no run id and `capabilities.threadStop === true` the client sends `thread.stop` (commands.ts:1029-1038). Otherwise it finds the run and sends `run.interrupt` with `holdQueue: true` (commands.ts:1083-1089). Upstream's server always sets `threadStop` (apps/server/src/environment/ServerEnvironment.ts:284). Stopping an app-owned subagent sends `subagent.stop` first (commands.ts:996-1012).
  - **Opening a thread** sends `thread.visit` with `visitedAt` (commands.ts:750-758). It is the command a real client sends most.
  - Force stop is gated by `threadForceStop` (**inferred**).
- **`launchThread`** (U), commands.ts:899.
- Turn progress arrives on the `subscribeThread` stream.
- **`subscribeCommandOutput`** (S), ws.ts:3117. Gated by `commandOutputStreaming`: the web client mounts a command row's output panel, and so subscribes, only when `environment.capabilities.commandOutputStreaming === true` (apps/web/src/components/chat/CommandOutputPanel.tsx:15-19, used by V2ItemInspector.tsx and BackgroundWorkDetails.tsx). Upstream's server sets it unconditionally (apps/server/src/environment/ServerEnvironment.ts:277). talia sets it since it serves the method.

### Diff and git panel

Diff calls live in client-runtime state/orchestration.ts; VCS calls in state/vcs.ts:172-585.

- **Diffs:** `getTurnDiff` (U) and `getFullThreadDiff` (U).
- **Status:**
  - `subscribeVcsStatus` (S), vcs.ts:440/510.
  - `subscribeVcsBranch` (S), vcs.ts:498. Gated by `vcsBranchStatus`; when the flag is not `true`, the client calls `subscribeVcsStatus({...input, includeRemote:false})` instead (rpc/client.ts:590-621).
  - `vcsRefreshStatus` (U), vcs.ts:528-539.
  - `vcsRefreshBranch` (U), called only when `vcsBranchStatus` is set (rpc/client.ts:623-641).
- **Actions:**
  - `vcsPull` (U).
  - `gitRunStackedAction` (S).
  - `vcsListRefs` (U) lists branches and their associated worktrees. `vcsCreateRef` and `vcsSwitchRef` (U) create and switch branches; `vcsCreateWorktree` and `vcsRemoveWorktree` (U) manage worktrees. There is no branch-delete RPC for this panel.
- **Branch commits:** `reviewGetBranchCommits` (U, `review.getBranchCommits` on the wire), handled by `ReviewService`.
- **Review and pull-request methods** are gated by `pullRequests` (**inferred**). The Issues page filters environments by `serverConfig.environment.capabilities.issues === true` before loading (`apps/web/src/components/issue/IssuesPage.tsx:230`). `IssueThreadLinks.tsx:57` checks `issueLinkedThreads` separately. `IssueTrackerSettings.tsx:71` uses `issueTrackerAccounts` to enable adding accounts, not to decide whether to fetch `issueTrackers.list`. `linkedThreadRefreshes` is a pull-request signal (client-runtime `state/pullRequests.ts:1551–1567`), despite being adjacent to the issue flags in `ServerEnvironment.ts:238–241`.

### Settings

- `serverGetSettings` (U) reads and redacts the effective environment settings (`ws.ts:3659–3662`). The web settings panels usually read the config stream and write with `serverUpdateSettings` (`client-runtime/state/server.ts:1933–1962`). The update is `{patch, providerInstanceMutation?, sparseResult?, settingsDefaultsDigest?}`. If the sparse opt-in and digest match, its wire success is `{_tag: "SparseServerSettings", settings}`; otherwise it is the full redacted settings object (`contracts/src/settings.ts:2040–2062`). The live config stream sends `settingsPatched` to matching sparse clients and `settingsUpdated` to others; an environment rename sends a new config snapshot (`ws.ts:520–529, 869–884, 4543–4554`).
- `serverRefreshProviders` (U), state/server.ts:2307/2321.
- Many settings-page calls, state/server.ts:1853-2647 (not enumerated).
- Device state can be watched from chat overlays, the Device panel and Device Sources settings independently of secret flags. The app-wide agent-opened-device watcher starts with a floating device or when both device support and agent access are enabled (`apps/web/src/components/preview/agentOpenedPreviews.ts:313–340`). Other secret and auth gates were not traced here.

### Terminal

All in client-runtime state/terminal.ts:72-282.

- Streams: `terminalAttach` (S), `terminalObserve` (S), `subscribeTerminalMetadata` (S, :163).
- Unary: `terminalOpen`, `terminalWrite`, `terminalResize`, `terminalClear`, `terminalClose`.
- The wire tags are `terminal.attach`, `terminal.observe`, `terminal.open`, `terminal.write`, `terminal.resize`, `terminal.clear`, `terminal.close`, and `subscribeTerminalMetadata`. There is no separate list RPC: the metadata stream starts with the list and then sends `upsert` and `remove` events.
- Attach opens a missing terminal when given a cwd. Observe never starts one. The client resumes matching attachments using `sessionGeneration` and `afterSequence`; an explicit close leaves a tombstone so reconnect does not reopen it. The shell outlives a socket disconnect, but the disconnected viewer no longer sizes the PTY or owns query replies.

---

### Measured: what a remote client calls first

Observed from a real installation's trace log. Its clients were connected to a remote environment, so calls that only a primary environment gets are not in it.

- `subscribeServerConfig` and `subscribeShell` come first, within milliseconds of each other, on every connection that made a call.
- Within the first second, on most connections: `subscribeAuthAccess`, `getOlderSettledThreads`, `subscribeProjectClones`, `assetsCreateUrl`, `serverReportClientActivity`, and on about half `subscribeThread`, `subscribeVcsBranch`, `subscribeDeviceState`, `subscribeTerminalMetadata`, `previewReportProfiles`, `serverGetUsageSummary`.
- Not seen: `subscribeServerLifecycle`, `subscribeResourceTelemetry`, `launchThread`, `getTurnItem`, `getThreadProjection`, `getTurnDiff`, `getFullThreadDiff`, the settings calls, and HTTP `GET /api/orchestration/shell`. A span is written when it ends, so a stream that was still open is not counted.
- `serverReportClientActivity` is the most frequent call by a factor of five.

## 1(b). What the client does on failure, unknown method, or no answer

### Generic stream handling

`subscribeDynamicMapped` (packages/client-runtime/src/rpc/client.ts:316-524) handles every subscription the same way:

| Outcome | Client behaviour |
|---|---|
| Transport failure | Resubscribe on the same session with backoff: 1s base, doubling, capped at 30s. Exception: `searchThreadStream` waits for the next session. |
| Chunk decode failure (SchemaError Die), no `onDefect` handler | Resubscribe. |
| Expected `Fail`, with `onExpectedFailure` | The handler runs. The client then retries if `retryExpectedFailureAfter` is set and the error is not an auth failure. |
| `Die`, with `onDefect` | Parks until the next session or a resubscribe. |
| Interrupt only | Parks. |
| Anything else | `Stream.failCause`, which surfaces to the UI. |

An unknown-method Die on a stream therefore does not crash the app; that feature just stays dead. The exact UX per call site is **inferred**.

### Specific streams

- **`subscribeServerConfig`** (session.ts:565-797)
  - If the first snapshot fails to decode: `ConnectionBlockedError` "unsupported".
  - A later decode failure is a transient error, and the client reconnects.
  - A clean end or a server interrupt triggers `configSubscriptionClosed`, which closes and reconnects the session. This stream must stay open forever.
  - If the first item never arrives, the session never resolves (**inferred**: it hangs until a timeout or ping failure).
  - `initialConfig.config.environment.environmentId` must equal `connection.environmentId`; otherwise the client raises a mismatch error (session.ts:805-821).
  - If deltas or check-stamps name an unknown provider, the client resubscribes without the delta flags.
- **`subscribeShell`** (state/shell.ts)
  - If `synchronized` does not arrive within 30s, the client enters an error state and reloads (shell.ts:148, 428-483).
  - `onDefect`: error state, then reload with backoff.
  - `onExpectedFailure`: error state, then retry after 250ms.
  - Clean EOF before `synchronized`: error and reload.
  - A `synchronized` marker that arrives without a snapshot is treated as `snapshot-required` and triggers a reload.
  - `snapshot-required` triggers a reload.
  - A patch whose target row is missing is treated as `snapshot-required`.
- **HTTP shell snapshot:** any failure (404, timeout, decode error) is caught as `Option.none`, logged, and the client falls back to the socket snapshot (shellSnapshotHttp.ts).

### Unary calls

- Errors surface as rejected mutations or atom errors, mostly as toasts (**inferred**; I did not read the component handling).
- `serverGetConfig` swallows every error (supervisor.ts:683-686).
- A `serverProbe` failure is non-fatal (**inferred**).

### No answer

- If no frame arrives within 15s, the client declares the socket dead and reconnects.
- A unary call that never gets an answer hangs its caller. I found no per-call timeouts apart from the HTTP shell (20s) and the supervisor's getConfig refresh (**inferred** that there are none elsewhere).

---

## 1(c). ServerConfig shape and the minimal snapshot

### ServerConfig (packages/contracts/src/server.ts:1080-1159)

- **Required fields:**
  - `environment`, `auth`, `cwd`, `keybindingsConfigPath`, `keybindings`
  - `issues`, `providers`, `availableEditors`, `observability`, `settings`
- **Optional fields:** everything else, including:
  - `featureFlags`, `scratchWorkspaceRoot`, `newProjectsRoot`, `serverTime`, `homeDirectory`, `directEndpoints`
  - The capability booleans. The TS server's `loadServerConfig` (ws.ts:2412-2543) sets all of these to `true`:
    - `shellResumeCompletionMarker`, `shellThreadFamilies`, `threadLinkMetadata`, `shellOlderSettled`
    - `threadResumeCompletionMarker`, `threadSnapshotPagination`
    - `threadFind`, `threadFindProgressive`, `threadFindServerSkills`
    - `secretProviderSettings`, `secretReferences`, `secretRequestReferences`

### Sub-shapes

- **`environment`** (packages/contracts/src/environment.ts:20-309), the execution environment descriptor:
  - Fields: `environmentId`, `label`, `platform{os, arch, machine?}`, `serverVersion`, `orchestrationProtocolVersion?` (must be 2), `databaseMigration?`, `alwaysOn?`, `capabilities`.
- **`ExecutionEnvironmentCapabilities`** (environment.ts:94-251):
  - Every flag is optional. Only `repositoryIdentity` has a default (false).
  - Flags include `pullRequests`, `issues`, `vcsBranchStatus`, `attachmentUploads`, `fileAttachments`, `commandOutputStreaming`, `threadForceStop`, `wsAckWindow`, `shellThreadFamilies`, `repositoryIdentity`, and others.
- **`auth`**, `ServerAuthDescriptor` (packages/contracts/src/auth.ts:186-193): `{policy, bootstrapMethods[], sessionMethods[], sessionCookieName, serverUpdateScope?}`.
- **`observability`**, `ServerObservability` (server.ts:735-751):
  - Required: `logsDirectoryPath`, `localTracingEnabled`, `otlpTracesEnabled`, `otlpMetricsEnabled`.
  - `otlpLogsEnabled` defaults to false.
- **`settings`:** `{}` decodes. packages/contracts/src/settings.ts (~1825) defines `DEFAULT_SERVER_SETTINGS = Schema.decodeSync(ServerSettings)({})`.
- **`providers[]`**, `ServerProvider` (server.ts:271+):
  - Required: `instanceId`, `driver`, `enabled`, `installed`, `version` (nullable), `status`, `auth`, `checkedAt`, `models`.
  - `slashCommands` and `skills` default to `[]`.
  - Optional fields include `supportsConversationRollback`, `showInteractionModeToggle`, `supportedRuntimeModes`, and others.
- **`CompactServerConfig`** needs either `settings` or `sparseSettings`.

### Config stream events

- `ServerConfigStreamEvent` is a union, defined at server.ts:1398-1411.
- Members include `snapshot`, `compactSnapshot`, `settingsUpdated`, `settingsPatched`, `discoveryUpdated`, `providerStatusDeltas`, `checkStampsUpdated`, `keybindingsUpdated` and `providerStatuses`. The full keybinding and provider-status events are emitted with `version: 1` (`apps/server/src/ws.ts:4464`, `apps/server/src/ws.ts:4504`).
- **Lifecycle events** (server.ts:1423-1479): `welcome{environment, cwd, projectName, bootstrap*?}`, `ready`, `legacyThreadMigration`.
- **Client-side expansion:** `expandServerConfigStreamEvent` (client-runtime state/serverConfigProjection.ts:113-171).
  - A `compactSnapshot` with `keybindingsOverridesOnly` is merged with the client's default keybindings.
  - Plain events pass through unchanged.
- **Wire defaults** applied by the client: session.ts:342-353.

### Minimal first snapshot

```json
{"type":"snapshot","config":{
  "environment":{"environmentId":"<same as descriptor>","label":"local",
    "platform":{"os":"darwin","arch":"arm64"},"serverVersion":"x",
    "orchestrationProtocolVersion":2,"capabilities":{}},
  "auth":{"policy":"…","bootstrapMethods":[],"sessionMethods":["…"],"sessionCookieName":"…"},
  "cwd":"/…","keybindingsConfigPath":"/…","keybindings":[],"issues":[],
  "providers":[ { "…one ready provider…" } ],
  "availableEditors":[],
  "observability":{"logsDirectoryPath":"/…","localTracingEnabled":false,
    "otlpTracesEnabled":false,"otlpMetricsEnabled":false},
  "settings":{}}}
```

These parts are **inferred**: the envelope field names (`type` / `config`), the shape of `issues`, and the auth enum literals. Check them against server.ts and auth.ts before relying on them.

### Flags to leave absent until implemented

- **`wsAckWindow`**, unless Acks are honoured. Without it the client uses a window of 1.
- **`vcsBranchStatus`**: the client falls back to `subscribeVcsStatus`.
- **`shellThreadFamilies`** and **`shellOlderSettled`**: leaving these out avoids the omit modes. It does not avoid the HTTP loads: with both absent, the web app still requests `GET /api/orchestration/shell` for sidebar bootstrap and `GET /api/orchestration/threads/<id>/bounded` for the recent history window of each thread it opens (seen in a browser against talia, `crates/talia-server/tests/upstream/browser-check.sh`; handlers in `orchestration-v2/http.ts:217–231`, `281–351`). An unavailable HTTP route sends it to the socket streams, where it still asks for a bounded snapshot (`acceptBoundedSnapshot` follows `canLoadHistory`, not the HTTP answer; see "Opening a thread"). talia serves both routes and the bounded stream snapshot, and sends `threadSnapshotPagination`. Upstream itself would not answer 404 for an unknown `/api/` path: it falls through to the web app's `index.html` (`http.ts:919` when there is no static directory).
- **Find and pagination:** `threadSnapshotPagination`, `threadFind`, `threadFindProgressive`, `threadFindServerSkills`.
- **Secrets:** `secretProviderSettings`, `secretReferences`, `secretRequestReferences`.
- **Features:** `pullRequests`, `issues`, `attachmentUploads`, `fileAttachments`, `commandOutputStreaming`, `threadForceStop`. (talia now sets `attachmentUploads`, `fileAttachments` and `commandOutputStreaming`, each once the feature was served.)
- **`repositoryIdentity`**: defaults to false.

---

## 1(d). The three lists

### MUST IMPLEMENT

- **HTTP**
  - `GET /api/auth/session`, with the browser-session flow if pairing is used.
  - `GET /.well-known/t3/environment`, with a matching `environmentId` and `orchestrationProtocolVersion: 2`.
  - The `/ws` upgrade with cookie auth. A request without `orchestrationProtocol=2` must get a 426 JSON response `{code:"orchestration_protocol_incompatible", ...}` (ws.ts:4717-4899).
  - `GET /api/orchestration/shell` returns the active shell with an application sequence. An authenticated bounded thread snapshot is a separate, optional bootstrap of the opened conversation's timeline.
- **`subscribeServerConfig`**: the first item is a snapshot, and the stream never ends.
- **`subscribeShell`**: a snapshot, then `synchronized`, then live `project.updated` / `project.removed` / `thread.updated` / `thread.removed`. The project update carries the current project shell; a removal carries `projectId`. Both carry their application event `sequence` (`apps/server/src/ws.ts:1704–1728`).
  - Re-send `thread.updated` as a receipt for every event in `ACKNOWLEDGED_THREAD_EVENTS` (apps/server/src/orchestration-v2/ShellStream.ts). The optimistic UI waits for these receipts. The events are:
    - settled / unsettled, snoozed / unsnoozed, auto-settle-set
    - pinned / unpinned, pin-reordered, active-reordered
    - model-selection-updated, provider-switched
- **`subscribeThread`**: a snapshot, then `synchronized` (when `requestCompletionMarker` is set), then `event{sequence, event}`.
- **`dispatchCommand`** returning `{sequence}`.
- **`getArchivedShellSnapshot`** for the archive: archived shell rows, final user/assistant message counts, projects and application sequence (`ws.ts:2550–2581`, `ProjectionStore.ts:11867–11884`).
- **`launchThread`**, **`getThreadProjection`**, **`getTurnItem`**.
- **`serverProbe`** returning `{serverTime}`.
- **`subscribeServerLifecycle`**: `welcome{environment, cwd, projectName}`, then `ready`.
- **Projects:** `projectsMutate`, `projectsSearchEntries`, `projectsListEntries`.
- **Settings:** `serverGetSettings` and `serverUpdateSettings`.
- **Terminal methods**, if the terminal is in scope.
- **`getTurnDiff`**, **`getFullThreadDiff`** and **`subscribeVcsStatus`**, if the diff panel is in scope.

### MUST ANSWER WITH A VALID EMPTY OR DISABLED RESULT

| Method | Answer |
|---|---|
| `subscribeAuthAccess` | A revisioned snapshot with empty lists, then hold the stream open. |
| `subscribeResourceTelemetry` | The upstream handler sends the current `ResourceTelemetrySnapshot` and then live samples or health changes; subscribing retains the native sampling service. An unavailable monitor is represented in the snapshot's `health.native`, not as a silent stream or an empty host reading. |
| `subscribeVcsStatus` for a non-repo | A "not a repository" status. The shape is **inferred**. |
| `serverReportClientActivity` | void |
| `searchThreads` | An empty page. |
| `getThreadTitles` | `{}` or `[]` (**inferred**). |
| `projectsSearchContents` | Empty results. |
| `serverRefreshProviders` | The current provider list. |
| `assetsPersistChatAttachments` | An empty list when there are no attachments. |
| Settings-page reads | Empty collections (**inferred** per method). |

For streams, an open, silent stream is better than a Die. A Die parks the stream or sets off retry loops and log noise.

### MAY FAIL OR BE ABSENT (answer with a per-request Die)

- **`serverGetConfig`**: errors are swallowed.
- **`subscribeVcsBranch`** and **`vcsRefreshBranch`**: not called unless `vcsBranchStatus` is set.
- **`getOlderSettledThreads`** is used by the shelf when the shell supplies the older-settled cut. It pages by descending `settledAt` and ascending thread ID, or counts by project for `limit: 0`. Its server read does not require the caller to have used the omit mode (`client-runtime/state/olderSettledThreads.ts:233–274`, `ws.ts:2817–2837`, `ProjectionStore.ts:12070–12117`). **`getThreadFamily`**, **`searchThreadStream`**: gated (**inferred**).
- **`subscribeCommandOutput`** and **`subscribePromptSuggestion`**.
- **Pull-request, issue, review, secret and device methods.**
- **`gitRunStackedAction`**, **`vcsPull`**, and branch and worktree mutations: these are user-initiated and fail visibly.
- **Attachment upload URLs**, when the attachment flags are absent.
- **HTTP `GET /api/orchestration/shell`** and the thread snapshot/history HTTP routes: a fast 404 is fine, and the client falls back to the socket.

---

## 2(a). Structure of apps/server/src/ws.ts

| Lines | Contents |
|---|---|
| 1-348 | Imports |
| 349-563 | Config discovery helpers. `withLateConfigDiscovery` sends a snapshot or a `discoveryUpdated` event; a rename re-sends the snapshot. |
| 566-660 | Workspace snapshot and catalog helpers; suppression of changes that touch only `checkedAt`. |
| 661-745 | `withConfigDeltas` (`providerStatusDeltas`, `checkStampsUpdated`) |
| 746-889 | `withCompactServerConfigStream`: sends `compactSnapshot` / `settingsPatched` only when the client opted in AND its digests match. |
| 891-1060 | Equality helpers; `persistChatAttachments` |
| 1062-1177 | Error-context mappers |
| 1179-1207 | RPC groups. `ServerWsRpcGroup = WsRpcGroup.middleware(RpcInstrumentation)`. Handlers are split into two groups by prefix (server, pullRequests, issues, issueTrackers, provider, orchestration vs the rest); this split is a TS-only concern. |
| 1208-1349 | authAccess event mapping; client analytics query params; `hasCompatibleOrchestrationProtocol` (1261); `readSettingsClient` (reads `clientCapabilities`); `shouldUseBoundedThreadSnapshot` (= `acceptBoundedSnapshot`). |
| 1377-1636 | `subscribeOrchestrationV2Thread` |
| 1638-1989 | `subscribeOrchestrationV2Shell` |
| 1991-2646 | `layerWsRpc`, the per-connection setup; `loadServerConfig` at 2412-2543. |
| 2647-4700 | The handlers map. |
| 4711-4715 | `WS_RPC_SERVER_OPTIONS` (`disableFatalDefects: true`) |
| 4717-4899 | The `GET /ws` route |

### Thread stream (1377-1636)

1. Calls `ensureLegacyTranscript` first.
2. Encoding pipeline: text deltas, then compactItemBodies, then dedupe.
3. Snapshot:
   - If `acceptBoundedSnapshot`: `getThreadSnapshotWindow` with `rowLimit` 77 (`THREAD_HISTORY_SNAPSHOT_ROW_LIMIT`), `userTurnLimit` 10, `pruneOffWindowMessages` when `acceptPrunedOffWindowMessages` is also sent, and `deferWork` `"turn"` if both `acceptDeferredWork` and `acceptDeferredTurns`, `true` if `acceptDeferredWork` alone, `false` otherwise (ws.ts:1471-1484). `buildBoundedThreadStreamSnapshot` (`ThreadStream.ts:84`) builds the same fields as the bounded HTTP route (`historyCursor`, `hasMoreHistory`, `latestLocalTurnOrdinal`, `turnItemsOmitLocalVisible`, the id table) under `kind: "snapshot"`. The stream item's schema interns the ids when it is encoded, after the live encoders have seen the item.
   - Otherwise the full snapshot.
4. If `requestCompletionMarker`, appends `{kind:"synchronized"}` after the snapshot or the replay, in the same chunk, then streams live events after `snapshotSequence` (or the high-water mark after a replay).
5. Resume with `afterSequence` (ws.ts:1533-1631). A snapshot replaces the replay when:
   - `afterSequence` is ahead of the thread's newest event, or behind both it and the log's pruning mark (`event-log-pruned-through` in `orchestration_v2_projection_metadata`);
   - the gap holds more than 128 events, or more than 1 MiB of stored payload (`getAgentReplayStats`, prompts restored);
   - the gap holds a `thread.created` and the thread has a shell (a thread restored under its id);
   - the replay, after `coalesceLiveUpdatedEvents`, encodes to more than 1 MiB (`decideThreadResume`).
   - A `thread.deleted` in the gap does not force a snapshot: the replay starts at the last deletion.
   - Otherwise it replays the gap (unknown event types skipped), then streams live from the high-water mark. A cursor at the high-water mark replays nothing and gets only `synchronized`.

### Shell stream (1638-1989)

1. Loads the snapshot with the omit options, and enriches projects with `repositoryIdentity`.
2. Live events are grouped (512 per 50ms) and coalesced. Each event refetches the thread's shell row.
3. Repository-identity refreshes are sent as marked snapshots carrying `resolvedRepositoryIdentityRoots`.
4. The completion marker is `synchronized{throughSequence?}`.
5. Resume plans are `events`, `changes`, or `snapshot`. With `httpSnapshotFallback`, the server sends `snapshot-required` instead of a snapshot.
6. Output pipeline: `guardShellChains`, then `skipUnchangedThreadShells` (only when `acceptShellDeltas` is off), then `dedupeShellEnrichment`, then `applyShellStreamWireOptions`.

### Per-connection setup (1991-2646)

- `terminalViewerPrefix` is a UUID plus `client.id`.
- `rpcClientIds` is a Set; a finalizer removes its entries from the background policy when the connection ends.
- `authorizeEffect` performs the scope checks.
- `projectCommands` is permitted only with operate scopes.
- `loadServerConfig` (2412-2543) sets the capability booleans listed in 1(c), plus `featureFlags`, `scratchWorkspaceRoot`, `newProjectsRoot`, `serverTime` and `homeDirectory`.

### Handlers (2647-4700)

- **`dispatchCommand`** (2662): goes through `startup.enqueueCommand`, the readiness gate. Returns `{sequence}`; errors map to `OrchestrationV2DispatchCommandError`.
- **Orchestration reads:** `getTurnItem` 2724, `getTurnDiff` 2735, `getFullThreadDiff` 2745, `getThreadProjection` 2844.
- **Unary projection** (`ws.ts:2844–2952`): a record-only field selection skips transcript rows. A request for messages, turn items, or no field selection uses a bounded snapshot before slicing. The client Stop fallback (`packages/client-runtime/src/operations/commands.ts:1031–1058`) reads `runs`, `providerThreads`, and `turnItems` here to choose the interrupt target if `threadStop` is not advertised.
- **Force Stop and native child work** (`ws.ts:2718–2723`): delegate to `ThreadManagementService.forceStopThread` and `NativeChildWorkQuery.getNativeChildWork`, respectively.
- **`launchThread`** (2954): enqueued; returns its result with a projection.
- **`subscribeShell`** 3108.
- **`subscribeThread`** 3110: calls `threadViewers.view(threadId)`, scoped to the stream.
- **Other streams:** `subscribeCommandOutput` 3117, `subscribePromptSuggestion` 3123.
- **Server methods:**
  - `serverProbe` 3199, returns `{serverTime}`.
  - `serverGetConfig` 3201.
  - `serverRefreshProviders` 3318. `limitsOnly` awaits the registry's usage refresh (and refreshes external usage sources when no instance is specified), returns an empty provider list and publishes the limits on the config stream. Claude's refresh calls the probe with `"usageOnly"`, not the full version/model/settings check (`provider/Drivers/ClaudeDriver.ts:345–412`).
  - `providerConsumeResetCredit` 3496–3526. Source-backed requests go to `UsageLimitSources`. Instance-backed requests reject missing, disabled and unsupported instances; Claude chooses an advertised grant and serializes claims with retry keys per config directory before re-probing (`provider/Drivers/ClaudeDriver.ts:466–533`, `provider/resetCreditCoordinator.ts`).
  - `serverGetSettings` 3659, `serverUpdateSettings` 3663.
  - `serverReportClientActivity` 3706, records the `client.id` in `rpcClientIds`.
- **Projects:** `projectsSearchEntries` 3932, `projectsListEntries` 3958, `projectsReadFile` 3980, `projectsMutate` 4003 (enqueued).
- **Attachments and assets:** create upload URL 4045, delete 4046, `assetsCreateUrl` 4066, `persistChatAttachments` 4148.
- **VCS:**
  - `subscribeVcsBranch` 4150, `vcsRefreshBranch` 4151.
  - `subscribeVcsStatus` 4153, `vcsRefreshStatus` 4159.
  - `vcsPull` 4172.
  - `gitRunStackedAction` 4180 (stream).
  - Branch and worktree list/create/remove/switch 4243-4306.
- **Review:** 4307-4309.
- **Terminal:** 4310-4347.
- **`subscribeServerConfig`** (4410-4615):
  - The first item is the snapshot, sent via `rpcInitialItems`.
  - Live updates: keybindings, providerStatuses (debounced 200ms), settings.
  - Opt-in updates: themes, usageLimitSources, hostPressure. The theme event is `environmentThemesUpdated` with `payload.themes`, including a first list from `environmentTheme.streamChanges` even when empty. `environmentTheme.ts` reads `userdata/themes/*.json`; the web picker applies its selection locally. Server-wide theme listing, publishing and selection are the CLI and MCP theme services, not unary WebSocket theme calls.
- **`subscribeServerLifecycle`** 4616: snapshot events, then live.
- **`subscribeAuthAccess`** 4636: a revisioned snapshot, then changes.
- **`subscribeResourceTelemetry`** 4694.

### `/ws` route (4717-4899)

1. Without `orchestrationProtocol=2`, returns 426 JSON `{code:"orchestration_protocol_incompatible", ...}`.
2. Authenticates the upgrade by `wsTicket` if present (plus a DPoP proof for a bound ticket); otherwise it uses ordinary cookie, bearer or DPoP request authentication. Failures map to `EnvironmentAuthInvalidError` responses.
3. Applies `RpcAuthorization.layer(session.scopes)` and feature analytics.
   - The scope middleware fails with `rpcAuthorizationError(scope)`.
   - `deviceList` always needs `orchestration:read`. The handler returns immediately to read-only inspection for `inspectOnly` without `updateTool`; other retries and tool updates also need `orchestration:operate` (`ws.ts:4363–4373`, `apps/server/src/auth/RpcAuthorization.ts:399–403`).
4. Applies `withOutputWindow(protocol, {ackWindow})`, the socket heartbeat, and optional frame splitting.
5. Wraps the connection in `sessions.markConnected` / `markDisconnected`, and races `awaitInvalidation`: revoking the session closes the socket.

---

## 2(b). Compact encodings, and whether the server must emit them

### Shell wire (packages/contracts/src/orchestrationV2ShellWire.ts)

The stream item union is `ShellStreamItemBase` (packages/contracts/src/orchestrationV2.ts:2835-2951), wrapped by `withCompactShellStreamItemWire`. Its members:

- `synchronized{throughSequence?}`
- `snapshot-required`
- `cursor{sequence}`
- `snapshot{snapshot, resolvedRepositoryIdentityRoots?, compactShell?, idTable?}`
- `project.updated`, `project.removed`
- `thread.updated{location: active|archive}`
- `thread.patched{patch}`
- `thread.removed`

The same range defines `ShellSnapshot` and `ShellHttpSnapshot`.

`SubscribeShellInput` (orchestrationV2.ts:4651-4999) has these fields: `afterSequence`, `httpSnapshotFallback`, `knownProjectIdentities`, `requestCompletionMarker`, `omitIdleSubagents`, `omitOlderSettled`, `compactShell`, `compactIds`, `acceptShellDeltas`.

**Compact shell rows.** Enabled by `compactShell: true`; snapshots then carry the marker `compactShell: true`.

`THREAD_SHELL_WIRE_POLICY` (54-127) omits these fields:

- **Null** fields.
- **Default values:**
  - `createdBy` "user", `creationSource` "web", `runtimeMode` "full-access", `interactionMode` "default", `status` "idle"
  - `latestRunStopRequested` false, `latestRunBackgroundWake` false, `blockedOnThreadWait` false, `hasActionableProposedPlan` false
  - `pendingGuestMessageCount` 0, `itemCount` 0
- **Empty arrays:** `pendingBackgroundTasks`, `providerInstanceHistory`.
- **Derived fields:**
  - `providerInstanceId` = `modelSelection.instanceId`
  - `visibleItemCount` = `itemCount`
  - `updatedAt` = `settledAt ?? createdAt`
  - `lineage` defaults to `{parentThreadId:null, relationshipToParent:null, rootThreadId:id}`

`PROJECT_SHELL_WIRE_POLICY` (129-146): `defaultModelSelection` is null, `scripts` is an empty array, and `updatedAt` is derived from `createdAt`.

**Interning.** Enabled by `compactIds`.

- Frequency-gated: a string of length ≥2 that appears ≥2 times goes into an `ids` array and is replaced by its index.
- Project keys: `id`, `workspaceRoot`.
- Thread keys: `id`, `projectId`, `providerInstanceId`, `branch`, `worktreePath`, `activeProviderThreadId`, `latestRunId`, `activeRunId`.
- Also interned: `modelSelection.instanceId` / `model`, lineage parent and root IDs, `providerInstanceHistory`, `counts[].projectId`.

**Shell deltas.** Enabled by `acceptShellDeltas`. Implemented by `applyShellStreamWireOptions` in apps/server/src/orchestration-v2/ShellStream.ts:

- The server tracks the last row it sent, for up to 2048 rows.
- Unchanged rows within 5s are skipped.
- An empty diff becomes `cursor{sequence}`; a non-empty diff becomes `thread.patched{patch}`.
- `diffThreadShell` produces a sparse patch of at most 12 fields, or null.
- Without deltas, `skipUnchangedThreadShells` applies instead.

**Optional for the server? Yes, all three.**

- The decoder (orchestrationV2ShellWire.ts:574-602) is marker-driven. It expands only when `raw.ids` is an array and/or `raw.compactShell === true`; otherwise it passes the value through.
- Snapshot targets also fill missing `projects`, `threads` and `archivedThreads` arrays.
- So a server may always send plain rows and plain `thread.updated`, and never send `cursor` or `thread.patched`.

### Other ShellStream.ts details

- **`planShellResume`:**
  - A gap of ≤1000 events and ≤8 MiB is replayed as events.
  - Otherwise the changes log is used if available, else a snapshot.
- **Filtering and coalescing:**
  - Subagent transcript events are filtered out of the shell.
  - `coalesceShellApplicationEvents` keeps the latest event per aggregate.
- **Enrichment:**
  - `composeShellStreamWithEnrichment` sends the initial items first, then merges the tail with enrichment; the tail waits for downstream pull per batch.
  - `dedupeShellEnrichment` removes duplicate enrichment.
  - `shellStreamItemsFromInitialSnapshot` sends an authoritative snapshot plus a marked enrichment snapshot for roots that resolved to a null identity.
- **`shellStreamItemFromThreadShell`:** an archived or missing thread becomes `thread.removed` (location "active").

### Id-table (packages/contracts/src/orchestrationV2IdTable.ts)

- **Mechanism (`withRecordIdTable`):** in each record of the container, values under `id`, `*Id`, `*Ids`, and the nested `item` record are replaced by indexes into a per-response `ids` array.
- **Container key:**
  - `projection`, for thread stream snapshots and bounded snapshots.
  - The top-level records, for history pages.
  - Other stream items have no container, so the table does not apply to them.
- **Enabled by** `acceptCompactIds` on thread subscriptions; the server sets the `idTable` marker.
- **Optional for the server:** decoding only happens when `raw.ids` is an array.

### Thread stream (orchestrationV2.ts:4651-4999, apps/server/src/orchestration-v2/ThreadStream.ts)

`ThreadStreamItem` has four members:

- `synchronized`
- `snapshot{snapshotSequence, projection, historyCursor?, hasMoreHistory?, latestLocalTurnOrdinal?, turnItemsOmitLocalVisible?, idTable?}`
- `event{sequence, event}`. An event of unknown type decodes as `unknown-event` and is skipped.
- `text-delta{target: message|turn-item|plan, offset, chunk, occurredAt, updatedAt?, mirrorItemId?, mirrorUpdatedAt?, done?}`

Encodings and the request flags that enable them (the client sets these at threads.ts:1589-1599):

| Encoding | Flag | Details |
|---|---|---|
| Bounded snapshot | `acceptBoundedSnapshot` | Window with history cursor. `buildBoundedThreadStreamSnapshot` / `boundedSnapshotResponseFields`: checkpoint files are capped. |
| Deferred work | `acceptDeferredWork` | Turn items carry the wire-only `deferredWork{cursor, itemCount, lastOrdinal, deferredTurn?}` (orchestrationV2.ts:1910-1924). |
| Deferred turns | `acceptDeferredTurns` | `deferWork: "turn"`. |
| Compact turn items | `acceptCompactTurnItems` | `omitLocalVisibleTurnItems` sets `turnItemsOmitLocalVisible`. |
| Compact ids | `acceptCompactIds` | id-table, as above. |
| Compact and deduped bodies | `acceptCompactItemBodies`, `acceptDedupedBodies` | `*Omitted` markers: `textOmitted`, `filesOmitted`, `promptOmitted` / `resultOmitted`, `outputOmitted`. The client fetches full bodies with `getTurnItem` (**inferred**). |
| Pruned off-window messages | `acceptPrunedOffWindowMessages` | Behaviour not read in detail. |
| Text deltas | `acceptTextDeltas` | Below. |

**Text deltas** (`withLiveTextDeltas` in ThreadStream.ts):

- Only append-only streaming updates of `message.updated`, `turn-item.updated` and `plan.updated` become `text-delta{offset, chunk}`.
- A message update followed by its mirrored `assistant_message` turn item is fused into one delta that carries `mirrorItemId`.
- The encoder's memory is seeded from the snapshots.

**Optional for the server? Yes (inferred).**

- The server emits each compact form only on opt-in, and the schemas keep the plain fields.
- So a full plain snapshot plus plain `event` items should decode.
- How the client treats a full snapshot when it asked for a bounded one was not read. It no longer matters for talia, which sends the bounded one.

### Config stream compact forms

- **Optional:** `compactSnapshot` and `settingsPatched` are sent only when the client opted in and the digests match (ws.ts:746-889). Plain `snapshot` and `settingsUpdated` are always accepted.
- **Keybindings trick:**
  - A `compactSnapshot` with `keybindingsOverridesOnly: true, keybindings: []` gives the client its default shortcuts (serverConfigProjection.ts:113-171).
  - A plain snapshot with `keybindings: []` probably means no shortcuts (**inferred**).

---

## 2(c). Per-connection behaviours a reimplementation must copy

1. **Upgrade.**
   - Reject a request without `orchestrationProtocol=2` with 426 `{code:"orchestration_protocol_incompatible"}`.
   - Authenticate by ticket, or fall back to cookie, bearer or DPoP; map failures to `EnvironmentAuthInvalidError`.
   - Bind the session scopes, and enforce them per method with `rpcAuthorizationError(scope)`.
2. **Session lifecycle.**
   - Call `markConnected` and `markDisconnected` around the connection.
   - Close the socket when the session is invalidated or revoked.
3. **Defect frames.** Never send a socket-level `Defect`. Unknown or failed methods get a per-request `Exit` Die.
4. **Ping and heartbeat.**
   - Answer `Ping` with `Pong`.
   - The TS server also sends `{"_tag":"Pong"}` after 20s with no writes (apps/server/src/socketHeartbeat.ts). The client pings when idle, so this is a backstop.
5. **Frame splitting.** Optional, and only when the `frameParts` query param is present: 48 KiB parts, `\u001e` prefix on every part except the last.
6. **Ack window** (apps/server/src/terminal/OutputProtocol.ts:1-200). There are two options:
   - Ignore Acks, send freely, and do not advertise `wsAckWindow` (**inferred** safe).
   - Or copy `withOutputWindow`:
     - `subscribeServerConfig`, `subscribeShell` and `subscribeThread` are count-windowed.
     - Terminal streams are byte-windowed, with a 64 KiB cap, at most 8 pending, and Acks released 1-for-1.
     - The server synthesizes local Acks until the window is full; a client Ack releases `ackWindow` entries.
     - When `ackWindow > 1`, every stream is lazily windowed.
     - Terminal output is coalesced within a 10ms window.
   - Do not advertise `wsAckWindow` unless you honour it.
7. **Initial items in one chunk.** The initial items are emitted as one chunk, so the completion marker shares the initial chunk (apps/server/src/rpcInitialItems.ts).
8. **Thread viewers.**
   - `subscribeThread` holds `threadViewers.view(threadId)`, a per-thread counter, for the stream's lifetime. `isViewed` reads it, and the background policy depends on it.
   - `watchPreviewTheme` works the same way (ThreadViewers.ts).
9. **Client activity.** `serverReportClientActivity` adds the `client.id` to the connection's `rpcClientIds`. A finalizer removes them from the background policy on disconnect.
10. **Terminal viewer ID.** Each connection has a terminal viewer prefix made of a UUID plus `client.id`.
11. **Readiness gate.** `dispatchCommand`, `launchThread` and `projectsMutate` go through the startup command queue (`startup.enqueueCommand`).
12. **Operate scopes.** Project commands require operate scopes.
13. **Resume limits.**
    - Thread: 128 events or 1 MiB; a create or delete event, or pruned history, forces a snapshot.
    - Shell: ≤1000 events and ≤8 MiB as events, else the changes log, else a snapshot (or `snapshot-required` with `httpSnapshotFallback`).
14. **Shell live stream.**
    - Batches of 512 events per 50ms, coalesced to the latest per aggregate.
    - Subagent transcript events are excluded.
    - Acknowledged events are always re-sent as `thread.updated`.
15. **Config stream.**
    - Never ends.
    - Provider status is debounced by 200ms.
    - Changes that touch only `checkedAt` are suppressed.
    - Late discovery sends `discoveryUpdated`, or a fresh snapshot on rename.
16. **Completion markers.**
    - Shell: `synchronized` must arrive within 30s of subscribing.
    - Thread: `synchronized` follows the snapshot when `requestCompletionMarker` is set.

---

## Coverage

**Read in full**

- apps/server/src/ws.ts (all 4,899 lines, in chunks)
- packages/client-runtime/src/rpc/client.ts (653 lines)
- packages/client-runtime/src/rpc/session.ts (924 lines)
- packages/client-runtime/src/rpc/clientGroup.ts (72 lines)
- packages/contracts/src/orchestrationV2ShellWire.ts (653 lines)
- packages/contracts/src/orchestrationV2IdTable.ts (125 lines)
- packages/shared/src/socketFrameParts.ts
- apps/server/src/orchestration-v2/ThreadViewers.ts
- apps/server/src/rpcInitialItems.ts
- apps/server/src/socketHeartbeat.ts
- apps/web/src/routes/__root.tsx
- apps/web/src/connection/runtime.ts

**Read partially**

- apps/server/src/orchestration-v2/ShellStream.ts: 40-200 and 555-1114
- apps/server/src/orchestration-v2/ThreadStream.ts: 1-140 and 230-618
- apps/server/src/terminal/OutputProtocol.ts: 1-200
- apps/server/src/auth/RpcAuthorization.ts: middleware portion
- packages/contracts/src/orchestrationV2.ts: 1910-1924, 2835-2951, 4651-4999
- packages/contracts/src/server.ts: 271+ (ServerProvider), 735-751, 1000-1479
- packages/contracts/src/environment.ts: 20-309
- packages/contracts/src/auth.ts: 186-193
- packages/contracts/src/settings.ts: around 1825
- packages/contracts/src/environmentHttp.ts: endpoint list
- packages/client-runtime/src/state/shell.ts: 100-1459
- packages/client-runtime/src/state/shellSnapshotHttp.ts: 30-164
- packages/client-runtime/src/state/serverConfigProjection.ts: 113-171
- packages/client-runtime/src/state/server.ts: 850-900 and 1030-1100
- packages/client-runtime/src/state/threads.ts: 1589-1599
- packages/client-runtime/src/connection/supervisor.ts: 670-690
- packages/client-runtime/src/connection/resolver.ts and compatibility.ts: prepare, authorize and protocol check
- apps/web/src/environments/primary/auth.ts and target.ts
- Grep-level call-site maps only:
  - packages/client-runtime/src/operations/commands.ts: 750-758, 920-1090
  - client-runtime: state/orchestration.ts, state/threads.ts, operations/commands.ts, state/vcs.ts, state/terminal.ts, state/attachments.ts, state/projectCommands.ts, state/auth.ts, state/server.ts, rpc/backgroundActivity.ts, olderSettledThreads.ts
  - apps/web: lib/backgroundActivityReporter.ts, state/orchestration.ts, state/projects.ts

**Not read at all**

- Web component trees: sidebar, ChatView, Composer, settings panels, diff and git panel, terminal panel.
- The thread client reducer and the rest of state/threads.ts.
- The terminal client's error handling.
- The rest of supervisor.ts.
- The internals of the background-activity reporter.
- Provider and orchestration engine internals.
- The server's HTTP route handlers other than `/ws`.
- Most of the effect 4.2.0 RpcServer/RpcClient source. Statements about Effect RPC here are based on effect 4.0.0-beta.83, except where they say otherwise; note 11 has what was checked against 4.2.0.
