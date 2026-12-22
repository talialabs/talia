> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 4/6 (66%) of cited lines unchanged, 17% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Server boot and wiring, MCP, feature triage, memory
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; memory measured on a running T3 Code (Nightly) server the same day
- Scope: `apps/server/src` boot path (`bin.ts`, `binMain.ts`, `binCli.ts`, `entrypoint.ts`, `compileCache.ts`, `cliCompileCache.ts`, `legacyServerOwner.ts`, `serverActivation.ts`, `config.ts`, `bootstrap.ts`, `cli/server.ts`, `cli/config.ts`, `server.ts` (1409 lines), `serverRuntimeStartup.ts`, `serverOwnership.ts`, `serverRuntimeState.ts`, `serverLifecycleEvents.ts`, `launcherWatch.ts`, `os-jank.ts`, all in full); `orchestration-v2/runtimeLayer.ts` (full); `mcp/McpHttpServer.ts` (1955 lines, full), `mcp/McpSessionRegistry.ts`, `mcp/McpInvocationContext.ts` (full); every `mcp/toolkits/*/tools.ts` (tool names); `packages/contracts/src/desktopBootstrap.ts` (full); `serviceLauncher.ts` (lines 1-450 and 840-1758); `resourceTelemetry/DesktopTelemetryReceiver.ts` (lines 180-779); `apps/desktop/src/backend/DesktopBackendConfiguration.ts` (lines 70-120, 520-620) and `DesktopBackendManager.ts` (excerpts); `orchestration-v2/ProviderSessionManager.ts` (lines 800-920); `packages/shared/src/nodeSqliteClient.ts` (around lines 354-383, 741); `http.ts` (static serving, around lines 134-1016); the other files listed under "What was read"; line counts and import greps across all of `apps/server/src`.
- Pass: first pass (most feature areas were triaged from sizes and import evidence, not by reading their behaviour)

All paths are relative to the upstream repo root. Server source is `apps/server/src/` unless another path is given. **"Inferred"** marks claims not verified by reading code.

## Summary
- **Boot is lock first, then config, then the layer graph.** The order is: fast paths in `binMain.ts` (`--version`, ACP MCP bridge, speech/document/cursor workers), then the Effect CLI (`binCli.ts`), then `cli/server.ts`, then `server.ts`. Before anything opens the database, the server takes a process lock: an exclusive SQLite transaction on `userdata/server-owner.sqlite`. After that it builds one large layer graph and runs an ordered startup (`serverRuntimeStartup.ts`). Every HTTP request waits on a "command readiness" gate until startup finishes.
- **The desktop app talks to the server over file descriptors.**
  - fd3 carries a one-line JSON config (`DesktopBackendBootstrap`).
  - fd4 carries messages from the desktop to the server (shell PATH, update status, power snapshots).
  - fd5 carries messages back (`serverReady`, update requests, demand hints).
  - fd6/7 carry a browser CDP relay.
  - A Rust server must speak at least fd3, `shellEnvironment` on fd4, and `serverReady` on fd5, or the desktop launch times out.
- **MCP is large but not needed for basic chat.** About 21.5k lines in `mcp/` plus 1.3k in `mcpApps/`. It is one HTTP endpoint at `/mcp` using in-memory bearer tokens issued per provider session. [Note 23](23-mcp-server.md) is the full study; this note's MCP section is its first outline.
  - The Claude adapter adds the `t3-code` MCP server only when an MCP session exists. Without one, it still passes the user's own MCP servers and leaves out the T3 system-prompt sections.
  - MCP can be deferred, with one condition: the user's own MCP servers are carried in the same session config and must still be passed through.
- **Most feature areas can be stubbed.** Orchestration-v2 imports preview, device, scheduledTasks, scheduling, textGeneration, telemetry, usage, issue, peer, workflows, guest, feedback, secrets and mcp/mcpApps, mostly through `runtimeLayer.ts` and `ResourceCleanupService`. Most of those can be no-op services. Nothing in orchestration imports relay, speech, resourceTelemetry, policy, htmlRender, assets, diagnostics, milestones, triage, desktopUpdate or review.
- **Memory: measured 394 MB RSS / 508 MB footprint, and the V8 heap dominates.** On a live server (Electron run as Node, up for some hours), about 386 MB is dirty in VM tag 16, which I infer is the V8 heap cage, and 114 MB in tag 14, which I infer is PartitionAlloc / external buffers. My reasoning for the cause (inferred): the whole module graph (every provider SDK, Effect, about 127k lines of orchestration) loads eagerly, plus 6–7 worker-thread isolates (4 SQLite readers, 1 writer, 1 checkpoint, 1 spawn worker). Speech and Playwright load only on first use.

## Boot sequence

### 1. `bin.ts` (entry)
- On Linux it writes `/proc/self/comm` = `t3`. It ignores errors on stdout/stderr (EPIPE).
- `argv[2] == "__service-launcher"` runs `cli/serviceLauncher.ts` `runServiceLauncherCli`, a standalone supervisor with no Effect.
- `argv[2] == "__process-launcher"` runs `NodeChildProcessProxy.run`.
- Anything else runs `loadCliMain` (installs the Node SEA asset module hooks), then `runCliCommand`.

### 2. `binMain.ts` fast paths (before the full CLI graph loads)
- `--version` / `-v`.
- Installs socket guards: `outboundHttp` ignores the macOS type-of-service EINVAL and uses `extendConnectionAttemptTimeout`.
- `__document-text`: yauzl document-text extraction worker. Exit 2 means the document was rejected.
- `__managed-chatgpt-token`.
- `acp-mcp-bridge` and `acp-mcp-call`: the `AcpMcpStdioBridge` fast path. ACP agents spawn it per session or per tool call.
- `__speech-worker synthesis|discover|model`.
- `__cursor-sdk-worker`.
- Otherwise: `enableCliCompileCache`, `attachConsoleStdin`, then import `binCli.runCli`.
- Compile cache location (`cliCompileCache.ts`): `XDG_CACHE_HOME` or `~/.cache` on Linux, otherwise tmpdir, under `/t3code/compile-cache`. `compileCache.ts`: `flushCompileCache` runs after startup unless a prepared server cache is in use.

### 3. `binCli.ts` (Effect CLI "t3")
- With no subcommand the handler is `runDefaultServerCommand`.
- Subcommands:
  - `help`, `acp-mcp-bridge`, `acp-mcp-call`
  - `start`, `serve`, `app`, `pair`, `auth`, `environment`, `browser`, `project`, `thread`, `feedback`, `workflow`, `up`, `status`
  - `service`, `update`, `install`, `uninstall`, `__service-launcher` (unlisted)
  - `claude-history`, `speech-worker`, `ssh-helper`, `service-preflight`, `theme`, `trace`, `doctor`, `policy`, `triage`
  - `connect` (an "unavailable" stub when there is no cloud public config)
- `runCli` offers to install the CLI, then runs `NodeRuntime.runMain` with NodeServices, NodeCrypto and Net.
- **v1 Rust needs:** the default server command, `start`/`serve`, `--version`, and `acp-mcp-bridge` only if ACP agents with MCP are in scope.
- **A desktop-launched server needs none of the other subcommands.** `project`/`thread`/`doctor` are CLI processes that open and write the same DB directly (see Traps).

### 4. Config resolution (`cli/config.ts`, `config.ts`, `bootstrap.ts`, `os-jank.ts`)
Precedence is **flag > env > bootstrap envelope**.

| Flag | Env |
|---|---|
| `--mode web\|desktop` | `T3CODE_MODE` |
| `--port` (default 3773) | `T3CODE_PORT` |
| `--host` | `T3CODE_HOST` |
| `--base-dir` (or positional `[cwd]`) | `T3CODE_HOME` |
| `--dev-url` | `VITE_DEV_SERVER_URL` |
| `--no-browser` | `T3CODE_NO_BROWSER` |
| `--bootstrap-fd` | `T3CODE_BOOTSTRAP_FD` |
| `--auto-bootstrap-project-from-cwd` | `T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD` |
| `--log-websocket-events` | `T3CODE_LOG_WS_EVENTS` |
| `--tailscale-serve`, `--tailscale-serve-port` | `T3CODE_TAILSCALE_SERVE`, `T3CODE_TAILSCALE_SERVE_PORT` |
| `--lan` | `T3CODE_LAN` |

Other env vars:
- `T3CODE_LOG_LEVEL`
- `T3CODE_TRACE_*`: max bytes 10 MB, max files 10, batch window 1000 ms
- `T3CODE_OTLP_*`
- `T3CODE_DEV_ALLOWED_ORIGINS`
- `T3CODE_DEV_AUTH_TOKEN` (at least 32 chars)

`resolveServerConfig` does the following, in order:
1. Reads the bootstrap envelope (`readBootstrapEnvelope`). It reads one JSON line from `/dev/fd/N` on macOS, falling back to a direct stream or socket, with a 1 s timeout. EBADF/ENOENT means "no envelope".
2. Resolves the base dir: `T3CODE_HOME`, default `~/.t3` (`os-jank.ts` `resolveBaseDir`).
3. In web mode, `rejectRunningServer`: refuses if `server-runtime.json` names a live pid (`kill(pid,0)`) and `isServerOwnershipHeld` is true.
4. Runs `ensureServerDirectories`.
5. Reads observability settings from `settings.json`.
6. Picks host and port:
   - Desktop defaults to host 127.0.0.1 and fixed port 3773.
   - Web picks an automatic port.
   - Private-network-only mode becomes 0.0.0.0 when `--lan` is set or the server is launcher-managed.
   - "localhost" is normalized to 127.0.0.1.

`deriveServerPaths` (`config.ts`):
- State dir is `<base>/userdata`. It is `<base>/dev` when a dev URL is set and the base was not given explicitly.
- Files and directories under it:
  - `statev2.sqlite`
  - `keybindings.json`, `settings.json`
  - `themes/`, `caches/` (provider status cache at `<base>/caches`)
  - `worktrees/`, `workflows/`, `caches/worktree-checkouts`
  - `attachments/`, `browser-artifacts/`
  - `logs/` (`server.trace.ndjson`, `provider/events.log`, `terminals/`)
  - `anonymous-id`, `environment-id`, `server-runtime.json`, `secrets/`

`ensureServerDirectories`:
- mkdir for every path above.
- `markNoCopyOnWrite` before the DB exists.
- chmod the state dir to 0700.
- `sweepStalePendingAttachments`.

`resolveStaticDir`: `./client` beside the bundle, or `../../web/dist`. Static serving (`http.ts`, around lines 833-1016) reads `client/.vite/manifest.json`. Manifest assets get `public, max-age=31536000, immutable`; everything else gets `no-cache`.

`fixPath` (`os-jank.ts`):
- Hydrates `HOME`.
- Unless `shellEnvironmentPrepared`, reads `PATH`, `__MISE_DIFF`, `FNM_MULTISHELL_PATH`, `JAVA_HOME` and `T3CODE_FEATURE_FLAGS` from the login shell (5 s timeout, retry after 20 s), with a `launchctl` PATH fallback on macOS.
- Also provides `refreshPathFromLoginShell`.

### 5. Desktop → server launch (`apps/desktop/src/backend/DesktopBackendConfiguration.ts` 70-120 and 520-620; `DesktopBackendManager.ts` excerpts)
**Command:** `process.execPath` (the Electron binary) with `ELECTRON_RUN_AS_NODE=1`:
`[--require <dist-electron/compileCache.cjs> (packaged only)] <app.asar>/apps/server/dist/bin.mjs --bootstrap-fd 3`.
The live process command line matched this.

**Env:** `T3CODE_DESKTOP_SHELL_DISCOVERY_PENDING=1`, `T3CODE_CLI_PATH`, `T3CODE_DESKTOP_HOST_SCOPE`. `captureOutput` is true.

**Envelope (`packages/contracts/src/desktopBootstrap.ts`, `DesktopBackendBootstrap`):**
- `mode: "desktop"`, `noBrowser`, `port`, `t3Home?`, `host`
- `desktopBootstrapToken`, `desktopBootstrapSecret?`, `desktopReadinessSecret?`
- `shellEnvironmentPrepared?`
- `tailscaleServeEnabled`, `tailscaleServePort`
- `otlp*Url?`
- `desktopTelemetryFd?` (4), `desktopTelemetryControlFd?` (5)
- `desktopAppUpdate?`
- `desktopBrowserFd?` (6), `desktopBrowserControlFd?` (7)
- `resourceMonitorPath?`

The same file defines `SERVER_EXIT_CODE_STATE_DIR_OWNED = 78`, `SERVER_EXIT_CODE_MANAGED_POLICY = 77`, and the markers `desktop-update-restart` and `desktop-update-in-progress` (TTL 60 s) in `<t3Home>/runtime`.

**fd4, desktop → server** (NDJSON; `DesktopTelemetryReceiver.ts` 180-779):
- `desktopTelemetryHello`.
- `shellEnvironment`: applies `PATH` and `NODE_EXTRA_CA_CERTS`, deletes `T3CODE_DESKTOP_SHELL_DISCOVERY_PENDING`, and emits path changes.
- `desktopUpdateStatus`.
- Host power snapshots.

**fd5, server → desktop:**
- `setDiagnosticsDemand`
- `setHostPowerIntervals` (defaults: 30 s active, 120 s idle)
- `serverReady`
- `requestDesktopUpdate`, `commitDesktopUpdate`, `cancelDesktopUpdate`

The receiver runs a stale check every 30 s.

**Readiness:** with a control fd, the desktop waits for `{"type":"serverReady"}` on fd5. A timeout fails the launch with `BackendReadinessTimeoutError`. Without a control fd it polls an HTTP readiness path. There is also a desktop readiness-proof route, served `private, no-store` (`http.ts`).

**Stop:** SIGTERM, then a force-kill after a grace period.

### 6. `cli/server.ts`
- `runServerCommand` dynamically imports `server.ts` and resolves config.
- Runs `raceFirst(runServer, awaitServiceLauncherStop → interrupt)`. The stop signal is the launcher's IPC "stop" message.
- Ensures `DatabaseMaintenance.runRequestedReclaim(dbPath)` runs.
- In desktop mode with a bootstrap token it wraps the server in `stopOnLauncherLoss` (`launcherWatch.ts`). That polls `process.ppid` every 2 s. When the parent changes it interrupts, then force-exits(1) after a 5 s grace.
- `serve` = headless: no browser, no auto-bootstrap.

### 7. `server.ts` (`layerMakeServer`)
1. **`acquireServerOwnership` runs first**, commented "Before anything opens the database" (`serverOwnership.ts`).
   - Lock file: `<stateDir>/server-owner.sqlite`, opened with node:sqlite `DatabaseSync`.
   - Runs `PRAGMA busy_timeout = 250; BEGIN EXCLUSIVE;` and holds that transaction for the life of the process.
   - Never unlinks the file.
   - `SQLITE_BUSY` becomes `ServerAlreadyRunningError`, exit 78.
   - Also refuses when the previous `server-runtime.json` has no `ownerId` and a legacy owner is alive. `legacyServerOwner.ts` runs `ps -p pid -o lstart=` to detect pid reuse.
   - Also refuses (`OlderBootServiceError`) when a pre-0.1.0 launchd/systemd service for the same home is loaded.
   - A watchdog stats the lock path every 5 s. If the inode or dev changes it logs an error and does not exit.
   - Release clears `server-runtime.json` only if the `ownerId` matches.
   - `isServerOwnershipHeld` opens the lock read-only with timeout 0. `holdServerOwnershipLock` is used by CLI migrations.
2. Creates the activation Deferred (`serverActivation.ts`). `forkParkedFiber` waits for activation before running background work, without a parent span.
3. `resolveLauncherPath`, then `fixPath({shellEnvironmentPrepared})`.
4. `layerHttpListening` marks the server as listening. `layerDesktopReadySignal` awaits command readiness, then calls `receiver.announceServerReady` (fd5).
5. `layerRuntimeState` writes `server-runtime.json` after activation. The format (`serverRuntimeState.ts`) is `{version:1, pid, ownerId?, host?, privateNetworkOnly?, port, origin, devUrl?, startedAt, serviceManaged?, serverVersion?, managedPolicy?}`, written atomically.
6. Tailscale serve starts after activation. The T3 Connect cloud desired-link reconcile is parked until activation.
7. `ServerRuntimeStartup.layerWithOptions({activate, abort, awaitAuxiliaryParked: runtimeStateParked, cloudLinkParked, routesReady, tailscaleParked})`.
8. **HTTP server:**
   - `ManagedLimits.checkServerReachability` runs before bind (managed policy, exit 77).
   - `rejectRequestsUntilServing` (migration progress).
   - `keepIdleConnections`, `guardHttpResponseWriteErrors`.
   - WebSocket uses perMessageDeflate.
   - `gracefulShutdownTimeout` is 0.
   - Router `maxParamLength` is 512.
   - **Global middleware `layerCommandReadiness`: every HTTP request awaits command readiness.**
9. **Routes:**
   - `EnvironmentHttpApi`: AuthHttp, McpOAuthHttp, PeerClientPairingHttp, CloudHttp, OrchestrationHttp, PullRequestHttp, ProjectHttp, speech HTTP, ServerHttp environment API, WebhookRoute, body limit.
   - OTLP traces proxy, desktop readiness-proof route, asset route, attachment upload route.
   - GuestHttp, LinkThreadHttp, DeviceHubProxy, ServerBrowserStream, PreviewTunnel.
   - static/dev route, `Ws.layer`, speech stream and synthesis audio routes.
   - `McpGatewayHttp` (`/mcp/up`), `McpHttpServer` (`/mcp`).
   - Also started: `RemoteDelegation.start` and `ThreadHandoff.start_`.
10. `layerServerRestart` sends SIGTERM to the server's own process for restarts when desktop- or launcher-managed.

### 8. Ordered startup (`serverRuntimeStartup.ts`)
1. `keybindings.start`.
2. `serverSettings.start`. Errors are logged, not fatal. `serverSettings.ts`, from its outline: `settings.json` is watched with fs.watch, including directory-replacement handling, and secrets are moved into the secret store.
3. Legacy v1 migration count, published as a lifecycle event.
4. `runOrderedV2StartupPhases`:
   1. `legacyV1ThreadImporter.reconcileShells`
   2. `providerRuntimeRecovery.recover`
   3. `orchestrator.recoverDelegatedTasks`
5. Forks `EffectWorker.runDaemon` (parked) together with `agentAwarenessRelay.start`. A relay failure interrupts the worker.
6. Web auto-bootstrap: creates a project for the cwd and a "New thread" using codex `DEFAULT_MODEL`.
7. Parked: `autoPull` of projects, which also loops at the automatic fetch interval when `backgroundPolicy.shouldRunHostWork`.
8. Parked: `importPendingTranscripts`.
9. Parked: heartbeat analytics, plus headless output or `openStartupBrowser` (web prints the pairing URL).
10. Await HTTP listening, then await the auxiliary parked fibers.
11. `launcher.prepareTrial` (update outcome).
12. Publish `welcome`, then `activate()`, then `signalCommandReady`, then publish `ready`.
13. `flushCompileCache`.

- **Finalizer:** fail the gate, interrupt the worker, `providerRuntimeRecovery.prepareForShutdown` ensuring `providerSessions.shutdown`, then `reconcile("shutdown")`.
- **A startup failure** calls `failCommandReady`, then abort (`Deferred.die` on activation).
- **Lifecycle events** (`serverLifecycleEvents.ts`): an unbounded PubSub that keeps the latest event per type (`welcome`, `ready`, `legacyThreadMigration`), with sequence numbers.

### 9. Self-update
`cloud/selfUpdate.ts` (partial) has two capabilities.

**Desktop-managed (mode desktop).**
- `DesktopAppUpdate` (`desktopUpdate/`, 317 lines; read via its test harness) relays over the fd channel: `requestDesktopUpdate` / `commitDesktopUpdate`, a two-phase prepare token and commit, with a 20 min timeout.

**Boot-service.**
- Downloads a pinned runtime from npm or a mirror, runs preflight, then calls `launcher.requestUpdate`.
- `pruneRuntimesOnStart`.
- `trackSwitchBlockReason` is derived from the DB migration head.

**Launcher (`serviceLauncher.ts`, partial).**
- Runtime lives at `<base>/runtime/versions/<v>/t3`. The launcher spawns `t3 serve` with env `T3_SERVICE_LAUNCHER_CONTEXT` (JSON `{protocol, childVersion, update?}`) and stdio IPC.
- **Child → launcher:** `request-update{targetVersion, dbPath}`, `prepared{updateId}`.
- **Launcher → child:** `update-accepted`, `update-rejected`, `committed`, `stop`.
- **Timings:** handoff delay 2 s, prepared timeout 30 min, terminate grace 5 s.
- **Disk:** minimum free 64 MB, disk retry every 30 s.
- **Exit 78:** the launcher goes idle and polls `stateDirOwned` every 30 s (two free probes in a row).
- **DB backup:** clone copy (`cp -c` on APFS) to `runtime/db-backup/<id>`, restored on rollback.
- Parses `service.env`. Bounds its log at 10 MB, checked every 10 min.
- Serving lock in `runtime/`; a separate launcher lock on Windows.

**Client side (`cloud/serviceLauncherClient.ts`).**
- The server is "managed" only when the IPC channel is connected, the context env is present, and `childVersion` matches.

**v1 Rust:** report no update capability. The desktop updates itself.

## Service graph and background loops
- **Platform:** config, ownership, runtime state, lifecycle events.
- **Persistence:** `persistence/Sqlite.ts` on top of `packages/shared/src/nodeSqliteClient.ts`.
  - Threads: `READER_POOL_SIZE` 4 reader worker threads plus 1 writer worker (around lines 354-383), plus a checkpoint worker thread on SQLite 3.51 or newer (around line 741).
  - PRAGMAs: `busy_timeout` 5000, `foreign_keys`, `auto_vacuum` INCREMENTAL (new DBs only), WAL, `synchronous` NORMAL, `checkpoint_fullfsync`, `temp_store` MEMORY, `journal_size_limit`.
  - `runMigrationsAsOwner`: other processes (the CLI) migrate only while holding the ownership lock.
  - `process/SpawnWorker.ts` spawns child processes from a worker thread ("Workers own the children, so only the worker waits").
- **Orchestration-v2 (`orchestration-v2/runtimeLayer.ts`, read fully):**
  - The core layer includes `McpAppRequests`, `McpSignIn` (mcpApps) and `McpSignInNotices`.
  - `layerProduction` adds: WorktreeBranchSync, ManagedProjectFolders, ThreadLaunch, ThreadImport, ScheduledTaskService, WorkflowRuntime (needs PeerMcpClient and PeerLinks), ThreadWorkspaceService, SecretRequests, FeedbackStore, GuestShareService, UsageLimitRecoveryWorker, ProviderContinuationWorker, AgentSessionScanner/Importer, ThreadWorktreeRestore, and the EffectOutbox prune worker.
  - Provided alongside: `ResourceCleanupService` (needs ScheduledTasks, DeviceService, PreviewManager) and `Scheduler`.
- **`ws.ts` (4899 lines)** imports about 45 services:
  - Agent and peer: AgentMcpServers, resolveAgentTools, Peer*, ThreadHandoff, McpAppRequests, McpSignIn.
  - Tasks and workflows: ScheduledTasks, Workflows, WorkflowRuntime, SecretRequests, FeedbackStore, GuestShareService, SecretCheck.
  - Updates and cloud: ServerSelfUpdate, NpmRelease, RelayTracing, ManagedProviders.
  - Preview and devices: ServerBrowser, DeviceService, PreviewManager, PortScanner.
  - Assets and review: AssetAccess, AttachmentUpload, ReviewService, DefectReporter.
  - Diagnostics: EventLoopMonitor, BackgroundPolicy, RpcInstrumentation, ProcessDiagnostics, ProcessResourceMonitor, ResourceTelemetry, HostResources, TraceDiagnostics, OtlpEndpointCheck.
  - Analytics and usage: AnalyticsService, FeatureUsage, UsageService, UsageLimitSources.
  - Issues, triage and text: TriageService, IssueService, IssueTrackerConnections, TextGenerators.
  - A port must at least answer or no-op these RPCs.
- **Client subscriptions** seen in client-runtime/web: `subscribeVcsStatus`, `subscribeServerConfig`, `subscribeServerLifecycle`, `subscribeTerminalMetadata`, `subscribeShell`, `subscribeThread`, `subscribeVcsBranch`, `subscribeResourceTelemetry` (web `state/server.ts` around line 2258; likely called at startup, inferred), `subscribePromptSuggestion`, `subscribePreviewEvents`, `subscribeWorktreeSetup`, `subscribeProjectClones`, `subscribeHtmlPreviewTheme`, `subscribeDiscoveredLocalServers`, `subscribeDeviceState`, `subscribeCommandOutput`, `subscribeAuthAccess`.

**Background loops** (interval; v1 verdict). Found by grep and partial reads; not every loop body was read.

| Loop | Interval | v1 |
|---|---|---|
| Ownership lock watchdog | 5 s | core |
| launcherWatch (parent pid) | 2 s | core (desktop) |
| Scheduler due-work tick (`scheduling/Scheduler.ts`, parked until activation) | 5 s | core |
| Socket heartbeat | 20 s | core |
| settings.json / keybindings fs.watch | event | core |
| VcsStatusBroadcaster per-viewed-root polling | polling | core (git) |
| ThreadSettlementService | 1 min | core |
| EffectOutbox prune | 1 h | core |
| DatabaseStorage compaction / reclaim status | 6 h / 1 min | core-lite |
| storageCleanup | 1 h | core-lite |
| SecretRequests | 1 h | core-lite |
| Workspace search index idle TTL (25k entries cap) | 15 min | core |
| SessionStore expiry, ProviderHostPathWatcher | — | core (inferred) |
| auto-pull projects | automatic fetch interval | stub |
| DesktopTelemetryReceiver stale check | 30 s | stub |
| NativeTelemetryClient via `t3-resource-monitor` binary | 1 s (battery 5 s, constrained 15 s) | stub |
| HostResources pressure | 5 s | stub |
| ProcessGroupMetrics | 1 min | stub |
| EventLoopMonitor | 30 s | stub |
| HeapAttribution sample | 1 s | stub |
| AnalyticsService flush | 10 s | stub |
| PortScanner poll | 3 s | built (`talia-server::port_scanner`) |
| ServerBrowser idle sweep (+1 s loop per page) | 1 min | defer |
| BackgroundPolicy | 15 s | stub |
| KeepAwake (`caffeinate -i -w <pid>`) | process | optional |
| PullRequestSyncReactor (quiet 5 min / slow 15 min) | 1 min tick | stub |
| PullRequestWatchReactor sweep | N min | stub |
| ThreadPullRequestService | 1 min | stub |
| IdleCompactionService | windows | stub (inferred) |
| replayMarkers | 1 h | stub |
| GuestShare / linkThread access recheck | 30 s | stub |
| PeerLinks retry | 1 s | stub |
| ConnectReachability | 5 min | defer |
| ManagedEndpointRuntime connector readiness / relay install retry | 30 s / 10 min | defer |
| managedTunnel origin check | 1 min | defer |
| HostEnrollment poll | — | defer |
| AgentAwarenessRelay backoff | 1–16 s then 60 s | defer |
| UsageLimitSources | at least 60 s | stub |
| UsageService persist debounce | debounce | stub |
| WorkflowEngine resume | — | stub |

## MCP

### Transports
- **`/mcp` HTTP** (`mcp/McpHttpServer.ts`, `layerMcpTransport`). Effect AI `McpServer.layerHttp` at `MCP_HTTP_PATH`.
  - Protocols 2025-06-18 and 2026-07-28. The first has sessions (`Mcp-Session-Id`, ended with `DELETE` because of `allowSessionTermination`); only the second is stateless (note 23, section 1.2).
  - An empty 200 is rewritten to 202.
  - Streaming responses end when the session is invalidated.
- **`/mcp/up/<name>`** (`mcp/McpGateway.ts`, comments only). A Labs feature that proxies the user's OAuth MCP servers and adds the upstream token.
- **stdio bridge** (`mcp/AcpMcpStdioBridge.ts`, head only). `acp-mcp-bridge` / `acp-mcp-call` relay JSON-RPC between stdio and HTTP `/mcp` with a bearer token, protocol 2025-06-18. Used by ACP agents.
- **Events and webhooks** (SEP-3415). Milestones come from `OrchestrationMilestones` → `MilestoneHub` (keeps 1000, `IDS_KEPT` 4000, subscriber backlog 256). They go out via `McpServer.registerEvent` and `McpWebhookTransport`, limited by `T3CODE_MCP_WEBHOOK_ALLOWED_HOSTS`.

### Auth and thread binding
- **Request handling** (`McpHttpServer.ts` auth middleware):
  - Any request with an `Origin` header gets **403**.
  - A bearer token is checked against `McpSessionRegistry.resolve` (agent token). A miss falls through to `McpClientAuthenticator` (OAuth outside client). The resource metadata URL is `/.well-known/oauth-protected-resource/mcp`.
  - When linked environments are off, a linked caller gets 403.
  - Request headers: `T3-Mode-Limit`, `T3-Sender-Thread`, `T3-Link-Label`, `T3-Link-Expires-At`, `t3-tool-exposure`, and a direct-tools header.
  - Forge cache: capacity 1000, TTL 1 min, 1 s wait.
- **`McpSessionRegistry.ts`** (read fully):
  - An in-memory Map from token hash (sha256) to scope.
  - `issue()` creates a uuid `providerSessionId` and a 32-byte base64url token.
  - Default capabilities: orchestration, worktree, pull-requests, issues, plus preview by default; an explicit set can be given instead.
  - Endpoint: `http://<bound host or 127.0.0.1>:<port>/mcp`.
  - Liveness window: 24 h idle, measured as the max of wall and monotonic clocks. An expired token stays expired until touched.
  - `revokeThread`, `revokeProviderSession`, `revokeAll`.
  - A module-level `activeMcpSessionRegistry` backs `touchActiveMcpThread`.
- **`orchestration-v2/ProviderSessionManager.ts` 800-920:**
  - On session prepare, reuses the credential if the capabilities (preview, device, background-wait, subagent) match. Otherwise it calls `revokeThread`, does a gateway forget, then issues a new one.
  - Then `mcpSessions.set({...config, tools: routeThroughGateway(...)})`. **The user's MCP servers (settings `mcpServers`) are carried in the same `McpProviderSession`.**
  - `RunExecutionService` touches the credential at the start of every provider turn (2289–2295) and hourly while the turn runs (2388).
- **Claude adapter** (`ClaudeAdapterV2.ts` excerpts, `claudeMcpQueryOverrides`):
  - With no `mcpSession`, no T3 server is added.
  - Otherwise: `mcpServers = {...user servers, "t3-code": {type:"http", url, headers:{Authorization}, timeout 65 min}}`.
  - `allowedTools: "mcp__t3-code__*"`, or a read-only list.
  - Skills are disabled via `sdkSettings.skillOverrides`.
  - The system prompt appends `T3_CODE_ORCHESTRATION_INSTRUCTIONS` and related sections only when the t3-code server is present.
- **Other providers:** Codex uses `CODEX_T3_MCP_SERVER` = `"t3-code"`. ACP agents use the stdio bridge.

### Access model
**`mcp/McpInvocationContext.ts` (read fully).**
- Capabilities: preview, orchestration, worktree, device, pull-requests, issues, background-wait.
- The caller is either a thread or an outside client.
  - A client caller has an OAuth session, an access level and a linked flag.
  - Access levels: read-only, approval-required, auto-accept-edits, auto, full-access.
- `clientModeCeiling` and `withRuntimeModeCeiling` cap the mode at the managed policy's `maxRuntimeMode`.
- `EnabledWhen` predicates: `hiddenFromSubagents`, `hiddenFromOutsideClients`, `hiddenWithoutBackgroundWait`, `hiddenFromThreads`, `linkedCallersOnly`, `hiddenWhileLinksOff`, `hiddenWhileFeedbackOff`, `hiddenUnlessWorkflowEvents`, `hiddenWithoutForge`.
- `requireMcpCapability`.

**`mcp/McpToolAccess.ts` (head only).**
- Declaration-only construction.
- `refuseReadOnlyClient` blocks writes.
- `writingCaller` loads the live caller and asserts it.
- Remote checks apply to linked-environment forwarding.

**Wrapping layers in `McpHttpServer.ts`.**
- Analytics: `mcp.tool.invoked` is sent only for handoff tools and failures.
- Tool result capture into `McpProviderSessions` (for ACP).
- Spans, client input (`InputRequired`), compact advertised schemas, strict top-level argument checking.
- Image tools: `preview_snapshot`, `device_screenshot` and `html_preview` cap snapshot text at 20 KB and save screenshots to `browser-artifacts/`.
- `tool_search` plus `tool_call` (registered directly) provide deferred exposure for ACP.

### Tool inventory
Names come from `mcp/toolkits/*/tools.ts`. Handlers were not read; descriptions are inferred from names. The recorded list, with every description, argument and listing rule, is [23-mcp-tool-catalogue.md](23-mcp-tool-catalogue.md). It has the same 100 names as the list below.

- **message:** `send_to_user` (read-only, `anthropic/alwaysLoad`, hidden from outside clients).
- **orchestrator:**
  - `orchestrator_capabilities`, `delegate_task`, `task_status`, `task_cancel`, `t3_workflow_stop`, `t3_background_wait`
  - `schedule_task`, `list_scheduled_tasks`, `delete_scheduled_task`
  - `request_secret` (polls every 500 ms per the `OrchestratorMcpService` outline)
  - `create_threads`
  - `t3_thread_list`, `t3_thread_read`, `t3_thread_update`, `t3_thread_send`, `t3_thread_wait`, `t3_thread_interrupt`, `t3_thread_handoff`
  - `t3_environment_links`, `t3_environment_link`, `t3_environment_unlink`
  - Per the outline of `mcp/OrchestratorMcpService.ts` (4197 lines): `delegateTask` and `createThreads` go through ThreadLaunchService; `scheduleTask` goes through ScheduledTaskService.
- **thread:** `t3_thread_organize`, `t3_queue`, `t3_pending_request`, `t3_thread_configure`, `t3_thread_transfer`, `t3_thread_search`, `run_scheduled_task_now`, `t3_submit_output`.
- **project:** `t3_project_list`, `t3_project_read`, `t3_project_create`, `t3_project_update`, `t3_project_delete`, `t3_project_clone`, `t3_thread_launch`, `t3_thread_import`.
- **worktree:** `t3_worktree_handoff`, `t3_worktree_status`, `t3_worktree_list`.
- **attachment:** `t3_attachment_prepare_upload`, `t3_attachment_discard`, `t3_thread_send_attachments`.
- **environment:** `t3_environment_read`, `t3_environment_preferences_update`, `t3_mcp_servers_read`, `t3_mcp_server_update`.
- **pullRequests:**
  - Linking and watching: `link_pull_request`, `link_pull_requests`, `unlink_pull_request`, `unlink_pull_requests`, `list_thread_pull_requests`, `watch_pull_request`, `unwatch_pull_request`.
  - Guides: `write_pull_request_guides`, `read_pull_request_guide`.
  - PR operations: `pull_request_read`, `pull_request_list`, `pull_request_create`, `pull_request_update`, `pull_request_respond`, `pull_request_review`, `pull_request_merge`.
  - CI: `ci_logs`, `ci_rerun`.
- **issues:** `list_issues`, `read_issue`, `create_issue`, `comment_on_issue`, `set_issue_state`, `link_issue`, `unlink_issue`, `list_thread_issues`.
- **preview:** `preview_status`, `preview_open`, `preview_dialog`, `preview_navigate`, `preview_resize`, `preview_set_appearance`, `preview_snapshot`, `preview_act`, `preview_evaluate`, `preview_wait_for`, `preview_recording_start`, `preview_recording_stop`.
- **previewControls:** `t3_preview_list`, `t3_preview_close`.
- **device:** `device_list`, `device_open`, `device_screenshot`, `device_close`.
- **html:** `html_render` (HtmlRenderToolkit), `html_preview`.
- **theme:** `t3_theme_read`, `t3_theme_set`.
- **feedback:** `t3_feedback`.
- **workflow:** `t3_workflow`.
- **toolSearch:** `tool_search`, plus `tool_call`.

**Sizes (non-test lines):**
- `mcp/` is about 21.5k in total:
  - `OrchestratorMcpService` 4197, `McpHttpServer` 1955
  - pullRequests handlers 1538 and tools 926
  - `McpClientOAuth` 801, project handlers 787, `PreviewAutomationBroker` 744
  - `WorktreeMcpService` 550, `McpToolAccess` 532
- `mcpApps/` is 1298: `McpSignIn` 819, `McpAppRequests` 225, `McpAppModelContext` 160, `McpAppSnapshot` 94.
- `mcpServerSecrets.ts` is 309 (not read).

### Does the core depend on MCP?
- **Chat, approvals and terminal do not.**
- **Hard couplings that remain:**
  - `ProviderSessionManager` imports `McpGateway`, `McpSessionRegistry`, `mcpEnvironmentReferences` and `resolveAgentTools`.
  - `RunExecutionService` imports `McpSessionRegistry`.
  - `RunExecution` and `TurnControl` import `McpAppModelContext`.
  - `runtimeLayer` imports `McpAppRequests` and `McpSignIn`.
- **Breaks without MCP:**
  - agent-driven delegation, sub-threads and `t3_thread_*`
  - `send_to_user`
  - `request_secret`
  - agent PR/issue/preview/device tools
  - ACP agents' T3 tools
  - outside agents (Claude Code / Codex attached via OAuth)
  - MCP events and webhooks
- **Still has to work without MCP:** passing the user's `mcpServers` from settings, and `McpProviderSession` bookkeeping (inferred to be needed for ACP).

## Feature triage table
Sizes are non-test lines. "STUB" means the core imports it and it has to exist as a no-op service or return an empty RPC answer.

**Import evidence (grep of orchestration-v2 imports):**
- **mcp:** ProviderSessionManager imports McpGateway, McpSessionRegistry, mcpEnvironmentReferences and resolveAgentTools. RunExecutionService imports McpSessionRegistry.
- **mcpApps:** McpAppModelContext in RunExecution and TurnControl. runtimeLayer imports McpAppRequests and McpSignIn.
- **preview:** PortScanner in ProviderSessionManager, PreviewAgentActivity, and Manager in ResourceCleanup.
- **device:** ResourceCleanup imports DeviceService.
- **scheduledTasks:** ResourceCleanup, runtimeLayer, and ThreadSearch (`webhookUrlToken`).
- **scheduling:** UsageLimitRecoveryWorker and runtimeLayer.
- **textGeneration:** ThreadLaunchService and ThreadTitleRegenerationService.
- **telemetry:** ProviderUsageAnalytics in ProviderEventIngestor, TurnStart and RunExecution.
- **usage:** UsageLimitSources in ProviderEventIngestor.
- **observability:** Metrics.
- **issue:** ThreadIssueService.
- **background:** ThreadPullRequestService.
- **peer:** runtimeLayer imports PeerLinks and PeerMcpClient (for workflows).
- **runtimeLayer also imports:** workflows, guest, feedback, secrets.
- **cloud:** `http.ts` imports `traceRelayRequest`.
- **Zero orchestration imports from:** relay, speech, resourceTelemetry, policy, htmlRender, assets, diagnostics, milestones, triage, desktopUpdate, review.

| Area | Size | Purpose / deps | Verdict |
|---|---|---|---|
| boot, config, ownership, runtime state, lifecycle, launcherWatch, os-jank | ~3k (inferred estimate) | Core startup | **CORE** |
| `resourceTelemetry/DesktopTelemetryReceiver` (fd4/fd5 subset) | part of 5148 | PATH handoff, `serverReady` | **CORE (subset)** |
| rest of resourceTelemetry, HostResources, diagnostics (741), observability (1374) | ~6k | Client subscribes to `subscribeResourceTelemetry` | **STUB** (empty stream) |
| textGeneration | 2544 | ThreadLaunch, thread titles | **CORE-lite** (titles); else STUB |
| assets | 2274 | Attachment upload and asset routes; chat images | **CORE** |
| secrets + settings secret store | 565 | Settings secrets; inferred to be needed for provider keys | **CORE** |
| keybindings | 848 | Settings | CORE |
| environmentTheme | 577 | UI theme | STUB |
| storageCleanup | 2515 | Hourly cleanup | CORE-lite |
| policy | 2075 | ManagedPolicy read by settings and limits; ffi-rs on Windows | **STUB** (no policy on macOS; inferred) |
| background | 661 | BackgroundPolicy, KeepAwake; used by ThreadPullRequestService | **STUB** (KeepAwake optional) |
| scheduling | 92 | Scheduler; imported by runtimeLayer | **CORE** (tiny) |
| scheduledTasks | 3720 (`ScheduledTaskService` 2890) | Imported by ResourceCleanup, runtimeLayer, ThreadSearch | **STUB** (empty list) |
| workflows | 9392 | WorkflowRuntime in runtimeLayer, needs peer | **STUB** |
| peer | 7365 | Environment links, remote MCP | **STUB** |
| preview | 9889 (ServerBrowser 4193, ServerBrowserPage 1516, PortScanner 1406, Manager 515) | Playwright browser, port scanning | PreviewManager and PortScanner built (`talia-server::preview`, `talia-server::port_scanner`); ServerBrowser not planned |
| device | 9374 | Expo device hub | **STUB** |
| usage | 5923 | UsageLimitSources, UsageService RPC | **STUB** (parse limits later) |
| issue | 1649 | ThreadIssueService | **STUB** |
| guest | 1400 | Share links | **STUB** |
| feedback | 1213 | FeedbackStore in runtimeLayer | **STUB** |
| telemetry | 1481 | Analytics; ProviderUsageAnalytics | **STUB** (no-op) |
| mcp, mcpApps | 21.5k, 1298 | See MCP section and [note 23](23-mcp-server.md) | **DEFER** for a first message (pass through user servers; no-op McpAppRequests/SignIn). Not for daily use: 21% of a measured day's commands came through MCP ([docs/design/mcp.md](../design/mcp.md) has the build order). |
| milestones | 665 | MCP events | **DEFER** |
| cloud | 11135 (29 files) | T3 Connect, self-update, service launcher | **DEFER** (behind `hasCloudPublicConfig`) |
| relay | 1062 (AgentAwarenessRelay 1003, HeldHooksWaker 42) | Phone notifications via the Connect relay | **DEFER** |
| desktopUpdate, selfUpdate | 317, 328 | Update relay | **DEFER** (capability null) |
| speech | 7610 | Out-of-process TTS/STT, katex | **DEFER** |
| htmlRender | 1598 | Headless Chrome rendering | **DEFER** |
| triage | 644 | GitHub triage | **DEFER** |
| review | 154 | Review service | **DEFER** |
| cli subcommands | 11466 (36 files) | CLI clients | **DEFER** except server/config |

Biggest `cloud/` files: CloudLink 1846, bootService 1709, pinnedRuntime 1103, ManagedEndpointRuntime 1033, CliTokenManager 674, ConnectReachability 547, serviceLauncherClient 454, HostEnrollment 434, serviceProtocol 382, serviceProtection 367, selfUpdate 328, managedTunnelStartup 268, RelayClientLedger 258, publicConfig 225, http 176, servicePreflight 172, environmentKeys 154, npmRelease 132.

Other top-level server files: `ws.ts` 4899, `http.ts` 1044.

Notes on individual areas (skimmed, not read in full):
- **relay:** `AgentAwarenessRelay` publishes agent activity to the T3 Connect relay for phone notifications. It is gated on the relay being configured and retries at 1–16 s, then 60 s. `HeldHooksWaker`, on tunnel connect, asks the relay to deliver held webhooks.
- **speech:** `MathSpeech` loads katex and speech-rule-engine lazily, in-process, and keeps them resident once loaded. `localSynthesisWorker` runs as a separate process and binds audio.cpp through koffi. `speech/native.ts` runs transcribe-cpp in a worker. Models are downloaded from the pingdotgg/audio.cpp GitHub releases.
- **preview:** `ServerBrowserContexts` loads playwright-core lazily on the first browser launch (`chromium.launch` / `launchPersistentContext` / `connectOverCDP`). `DesktopBrowserChannel` relays CDP over fds 6/7.
- **htmlRender:** renders with headless Chrome.

## Hosted-service dependencies
- **T3 Connect.** Uses the relay URL, Clerk publishable key and CLI OAuth client id fixed at build time in `cloud/publicConfig.ts`, plus cloudflared and the hosted app at https://app.t3.codes (and a nightly host). Without that config, `connect` becomes a stub and the cloud loops do not start (inferred from the gating).
- **Analytics** (`telemetry/AnalyticsService.ts`): `https://ingest.t3.codes/batch/`, configured by `T3CODE_TELEMETRY_ENABLED`, `_KEY` and `_HOST`. Flushes every 10 s, retries for up to 30 min, bounded by `maxBufferedEvents`.
- **Model manifest** (`provider/ModelManifest.ts`): fetched from `https://raw.githubusercontent.com/pingdotgg/t3code/main/apps/server/src/provider/model-manifest.json`. Cached at `stateDir/model-manifest.json`, with a bundled fallback.
- **npm registry:** `registry.npmjs.org/t3` for updates (`npmRelease`), and for CodexInstallation.
- **GitHub:** TriageService uses the repo URL. Speech models come from audio.cpp releases.
- **Desktop app updates** go through Electron, not the server.
- **The core needs no hosted service.** Every one of these degrades to off.

## Memory

### Measured (live server, 2026-12-07)
Tools: `ps`, `footprint`, `vmmap --summary` (a non-disruptive corpse snapshot; it warned "Can't examine target process's malloc zone PartitionAlloc"), `lsof | wc -l`.

**Process:**
- Electron "T3 Code (Nightly)" run as Node, the December 6 nightly.
- Command line: `--require .../dist-electron/compileCache.cjs .../app.asar/apps/server/dist/bin.mjs --bootstrap-fd 3`.

**Memory:**
- RSS 394 MB. Footprint 508 MB, peak 526 MB.
- **VM tag 16:** 386 MB dirty (258.5 MB resident plus 126.8 MB compressed or swapped; about 1.4 TB virtual; 1784 regions in total). I infer this is the V8 heap pointer-compression cage.
- **VM tag 14:** 114 MB (43.5 MB resident plus 72.2 MB compressed). I infer this is PartitionAlloc, i.e. Node Buffers and external memory.
- `__TEXT` 231.8 MB resident but clean: the shared Electron framework, not counted in footprint.
- Malloc tiny/small under 1 MB.
- 23 threads, 107 open fds.

**Children:** each `claude` CLI is a separate process of roughly 180–280 MB RSS. Helpers such as the resource monitor, the device hub and a tunnel add tens of MB each.

**App bundle:** `Contents/Resources` holds `app.asar` (247 MB), `app.asar.unpacked`, `apple-speech`, `resource-monitor`, `server-compile-cache` and `node_modules`.

**Heap growth per trace span** (max per span name, from `server.trace.ndjson`):

| Span | Heap growth |
|---|---|
| `ClaudeTaskOutputTail.tail` | up to 38 MB |
| `ws.rpc.subscribeVcsStatus` | 33 MB |
| `t3_thread_wait` / `waitForThread` | 18–30 MB |
| `ProviderSessionManager.releaseIfStillIdle` | 27 MB |
| `autoPullProjects` | 20–23 MB |
| `checkClaudeProviderStatus` | 22 MB |
| git status refresh | 11–21 MB |

`event-loop-stalls.ndjson` reports rssMb from 64 to 395. It is not certain these come from this process.

### Reasoned ranking (inferred, biggest first)
1. **Eager module graph and service construction.** Effect, about 127k lines of orchestration, every provider SDK (claude-agent-sdk, cursor, muse), the source-control packages and every feature layer are built at boot. A Rust core that leaves out the deferred areas removes most of this.
2. **Worker-thread isolates.** 4 SQLite readers, the writer, the checkpoint worker and SpawnWorker each have their own V8 heap and SQLite page cache, with `temp_store=MEMORY` on top.
3. **Transient spikes.** Git status, output tails, thread waits and provider-status checks build large strings and arrays. Measured growth is 20–38 MB per span.
4. **Caches and buffers.** All small one by one:
   - GitVcsDriverCore caches (3 × 2048)
   - CheckpointService (128)
   - CommandOutputHub (64 live / 16 finished commands, 16 KB append)
   - MilestoneHub (1000), MCP forge cache (1000)
   - npmRelease (32)
   - DocumentText Cache (capacity Infinity, TTL 0; in-flight dedupe only)
   - the analytics buffer and ProjectionStore results
5. **Lazy loads that stay resident once used:** Playwright, katex and speech-rule-engine.
6. **MCP session registry:** negligible.

**Target for Rust:** one process with a single SQLite writer and a small reader pool, no JS heap. The provider CLIs stay as separate processes, so the system total is still dominated by the `claude` children.

## Dependencies (native or unusual)
- **node:sqlite** (with a 3.51+ checkpoint path), **node-pty** (`terminal/NodePtyAdapter`), **@ff-labs/fff-node** (`workspace/WorkspaceSearchIndex`).
- **ffi-rs:** `policy/ManagedPolicy` (Windows registry), `vcs/CheckoutCloner`, `shared/managedPolicyFile`. The macOS clone path inside `CheckoutCloner` is not read; that it uses clonefile is inferred.
- **Speech:** koffi with `packages/audio-cpp` (`speech/localSynthesisWorker`), transcribe-cpp (`speech/native.ts`), `@breezystack/lamejs` (MP3), katex and speech-rule-engine (`speech/MathSpeech`).
- **playwright-core** (preview, lazy), **yauzl** (`zipArchive.ts`, `provider/documentTextWorker`), **tldts** (`mcp/McpServerIcons`).
- **Provider SDKs:** `@anthropic-ai/claude-agent-sdk`, `@cursor/sdk`, `@muse-code/sdk`.
- **Others:** proper-lockfile, saxes, smol-toml, stream-json, undici, diff, zod.
- **External binaries:** `t3-resource-monitor`, cloudflared, caffeinate, the expo device hub, the bundled `apple-speech` resource.
- **MCP:** the Effect AI `McpServer` would need a Rust MCP implementation (rmcp or a hand-rolled streamable HTTP server).

## Traps
1. **Two servers on the same T3 home.** The single-instance guarantee is the open `BEGIN EXCLUSIVE` transaction on `userdata/server-owner.sqlite`.
   - Rust must use exactly this SQLite lock: not flock, and never unlink the file.
   - Exit 78 on SQLITE_BUSY.
   - Take the lock before opening `statev2.sqlite`.
   - Otherwise a TS server and a Rust server will both write the DB. The inode watchdog only logs.
2. **`server-runtime.json`.** CLI `rejectRunningServer` and the launcher's `stateDirOwned` read `ownerId`, pid and port from it. Write it atomically after activation, and clear it only when the `ownerId` matches.
3. **CLI processes write the live DB directly.** `t3 project`, `t3 thread` and `doctor` open the server DB from another process with busy_timeout 5000 and migrate only while holding the lock. A Rust schema must stay migration-compatible, or migrations must be gated the same way.
4. **Desktop handshake.** Without `serverReady` on fd5 the launch times out. Without handling `shellEnvironment` on fd4 (PATH, `NODE_EXTRA_CA_CERTS`, clearing `T3CODE_DESKTOP_SHELL_DISCOVERY_PENDING`), provider CLIs are not found. Honour `shellEnvironmentPrepared` to skip the login-shell probe.
5. **Readiness gate and fixed port.** Every HTTP request blocks until command-ready. Clients expect the `welcome` and `ready` lifecycle events. Desktop mode uses the fixed port 3773.
6. **MCP tokens are in memory only.** A restart revokes them, so providers resumed after a restart must get new tokens. The endpoint URL comes from the bound host. Requests carrying `Origin` are refused.
7. **Exit codes have meaning.** 78 = state dir owned, and the launcher then idles and polls. 77 = managed policy.
8. **Database size.** The DB grows to several GB; the WAL is held to about 128 MiB (`journal_size_limit`). `runRequestedReclaim` runs at server exit, and compaction runs every 6 h.
9. **Legacy data.** The legacy v1 importer (`reconcileShells`) and the legacy `state.sqlite` still exist. The legacy owner check uses `ps lstart` to guard against pid reuse.
10. **Update markers.** Desktop update markers in `<home>/runtime` have a 60 s TTL and must not be misread as a crash.
11. **Background-service updates.** They need the `prepared`/`committed` IPC handshake. It does not apply to desktop-launched servers.

## What a Rust port needs for boot + MCP
Rough sizes are my estimates (inferred).

| # | Component | Rough size |
|---|---|---|
| 1 | Entry, args, env, envelope parse (fd3), path derivation, dir creation (0700, no-COW) | ~600 LOC |
| 2 | Ownership lock (SQLite EXCLUSIVE), runtime-state file, exit codes 77/78, legacy owner checks | ~400 |
| 3 | fd4/fd5 NDJSON channel (`shellEnvironment`, `serverReady`; ignore the rest) plus login-shell PATH fallback | ~400 |
| 4 | Startup orchestrator: readiness gate, lifecycle events, ordered recover/reconcile, graceful shutdown (SIGTERM, provider session shutdown), parent-pid watch | ~600 |
| 5 | HTTP/WS router skeleton: static files with the immutable-asset manifest, asset and attachment routes | ~800 |
| 6 | Stub services for each STUB row (empty RPC answers or streams) | ~1–1.5k |
| 7 | **Later:** MCP endpoint (streamable HTTP, token registry, capability filter), first with `send_to_user` and the `t3_thread_*` / `delegate_task` subset | ~3–5k; the full tool set is about 20k |

**Order:** 1 → 2 → 3 → 4 → 5 → 6, then MCP pass-through of the user's servers in the provider adapters, then the T3 MCP subset.

## Open questions
- Is `subscribeResourceTelemetry` needed for the UI to render? I infer an empty stream is fine. Not verified in the client.
- Can a Rust server share `statev2.sqlite` with a TS server version (migration head, `trackSwitchBlockReason`)? Or should v1 Rust use its own base dir?
- Which RPCs in `ws.ts` does the client call at startup and break on if they fail? Not enumerated.
- Should `acp-mcp-bridge` stay a TS sidecar until MCP is ported?
- Is `NODE_EXTRA_CA_CERTS` relevant for Rust-spawned providers? It still applies to Node-based provider CLIs (inferred).

## What was read
**Fully:**
- `apps/server/src/`:
  - `bin.ts`, `binMain.ts`, `binCli.ts`, `entrypoint.ts`, `compileCache.ts`, `cliCompileCache.ts`
  - `legacyServerOwner.ts`, `serverActivation.ts`, `config.ts`, `bootstrap.ts`
  - `cli/server.ts`, `cli/config.ts`, `server.ts`, `serverRuntimeStartup.ts`
  - `serverOwnership.ts`, `serverRuntimeState.ts`, `serverLifecycleEvents.ts`, `launcherWatch.ts`, `os-jank.ts`
  - `orchestration-v2/runtimeLayer.ts`
  - `mcp/McpHttpServer.ts`, `mcp/McpSessionRegistry.ts`, `mcp/McpInvocationContext.ts`
  - `mcp/toolkits/message/tools.ts`, `mcp/toolkits/toolSearch/tools.ts`
  - `relay/HeldHooksWaker.ts`, `scheduling/Scheduler.ts`
- `packages/contracts/src/desktopBootstrap.ts`.
- Docs: `docs/internals/01_architecture.md`, `02_effect-services.md`, `07_server-updates.md`; `docs/user/tools.md`, `outside-agents.md`, `background-service.md`, `cli.md`.

**Partially:**
- `serviceLauncher.ts` (lines 1-450 and 840-1758), `serverSettings.ts` (outline only), `resourceTelemetry/DesktopTelemetryReceiver.ts` (lines 180-779).
- `cloud/serviceLauncherClient.ts`, `cloud/selfUpdate.ts`, `cloud/publicConfig.ts`.
- `mcp/McpToolAccess.ts` (head), `mcp/AcpMcpStdioBridge.ts` (head), `mcp/McpGateway.ts` (comments), `mcp/OrchestratorMcpService.ts` (outline).
- All other `mcp/toolkits/*/tools.ts` (tool names only).
- `orchestration-v2/ProviderSessionManager.ts` (lines 800-920), `ClaudeAdapterV2.ts` (excerpts).
- `provider/ModelManifest.ts`, `telemetry/AnalyticsService.ts`, `speech/MathSpeech.ts`, `preview/ServerBrowserContexts.ts`.
- `persistence/Sqlite.ts`, `packages/shared/src/nodeSqliteClient.ts`, `process/SpawnWorker.ts`.
- `relay/AgentAwarenessRelay.ts`, `milestones/MilestoneHub.ts`, the HeapAttribution source.
- `http.ts` (static serving and cache headers).
- `desktopUpdate/` (via its test harness).
- `apps/desktop/src/backend/DesktopBackendManager.ts` and `DesktopBackendConfiguration.ts` (excerpts).

**Not read** (their triage rows rest on sizes and import evidence, not on behaviour):
- the other `cli/*` subcommand files, `mcpServerSecrets.ts`, `mcpApps/*`, the toolkit handlers
- most of `cloud/`, `peer/`, `workflows/`, `device/`, `speech/` (apart from MathSpeech), `usage/`, `policy/`, `issue/`, `guest/`, `feedback/`, `assets/`, `diagnostics/`, `triage/`, `secrets/`, `review/`
- `storageCleanup.ts`, `keybindings.ts`, `environmentTheme.ts`
