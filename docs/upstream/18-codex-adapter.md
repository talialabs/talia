> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 143/222 (64%) of cited lines unchanged, 26% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Codex adapter: the whole of `CodexAdapterV2.ts`, line by line
- Source: pingdotgg/t3code at commit 5c94125ba, read 2026-12-07
- Scope: `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts` lines 1–10360; `packages/effect-codex-app-server` (`protocol.ts`, `client.ts`, `_internal/shared.ts`, `replay.ts`, `scripts/generate.ts` 520–972); `apps/server/src/provider/CodexThreadRevert.ts`; parts of `CodexProvider.ts`, `codexLaunchArgs.ts`, `IdAllocator.ts` and `CodexAdapterV2.testkit.ts`. Checked against the 25 Codex recordings in `verifier/expected/codex/` and the 3 in `extra/`.
- Pass: second pass. Note 09 is the first pass over the same file; section 20 lists where it was wrong.

## How to use this note

This note describes everything the Codex adapter does: how it starts `codex app-server`, which frames it sends and when, how it turns Codex notifications and server requests into T3 provider events, and the state machine that ties turns, subagents, interrupts and rollbacks together. It is written for whoever ports the adapter to Rust and has to reproduce `verifier/expected/codex/` exactly.

Conventions:

- A bare line number such as `8477` means `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts:8477`.
- Other files are named by their path from the upstream repo root, or by package for `packages/effect-codex-app-server` (written `ecas/` below, so `ecas/src/protocol.ts`).
- "Native" means a Codex id (thread, turn, item). "Context" means an `ActiveCodexTurnContext` (1480).
- "Emit X" means `emitProviderEvent({type: X, driver: "codex", ...})`, which offers the event to the adapter's unbounded event queue (2750). Orchestration consumes the queue as the session's event stream.
- "Test clock" and "wall clock": Effect's `DateTime.now` follows the test clock in upstream's harness. `DateTime.nowUnsafe()` does not. Section 17 says which timestamps come from which.

Read section 19 before trusting a recording as a picture of the wire: the replay matcher normalises frames before comparing them.

---

## 1. Structural map

Almost everything is one closure: `openSession` runs from 2299 to 10358. Module-level helpers come first.

| Lines | Contents |
|---|---|
| 1–185 | Imports. Helper modules used: `CodexThreadRevert`, `ProviderTextDeltaCoalescer`, `CodexTurnTokenUsage`, `CodexManagedRuntime`, `CodexProvider`, `codexUsageLimits`, `CodexDeveloperInstructions`, `CodexMcpElicitation`, `CodexHomeLayout`, `codexLaunchArgs`, `mcpSession`, `failure` (`makeProviderFailure`, `makeProviderFailureTurnItem`, `makeProviderRetryTurnItem`, `PROVIDER_RETRY_BUDGET_MS`), `selectionTransition`, `subagentProjection`, `IdAllocator`, `runtimeInstructions`. |
| 186–560 | Constants, patch synthesis, approval prompts, token usage, client capabilities, error predicates, `codexTimestamp`, status maps. |
| 560–1110 | Status maps, skill sigil, background-command and subagent details, MCP and dynamic tool projection, legacy review decisions, permission and user-input answers, web-search patterns, runtime-mode defaults, `buildCodexTurnStartParams`, `providerSession`. |
| 1110–1480 | `providerThreadFromCodexThread`, goals, rollback and fork arithmetic, history metadata, retry progress, error classification. |
| 1480–1720 | `ActiveCodexTurnContext` and the other record types. |
| 1720–2170 | Client factory tag, thread config, `codexThreadRuntimeParams`, spawn, protocol logger and redaction, `layerAppServerClientFactory`. |
| 2170–2300 | `createCodexAdapterV2`: shadow home, settings, adapter options, the adapter object. |
| 2299–2570 | `openSession` start: client, context restore, event queue, `ensureInitialized`, retirement, deadline, state cells. |
| 2570–3020 | More state cells, startup phases, prompt suggestions, image work, goal updates, MCP startup failures, provider retry completion. |
| 3012–3600 | `registerRootTurn`, turn lookups, command and dynamic-tool tracking, terminalization, background terminals, `resolveItemPosition`, `nextProviderTurnOrdinal`. |
| 3599–4340 | Subagent task updates, child turns, selections, registration (both generations), plan ids, attachments. |
| 4340–5545 | `toCodexInput`, artifact builders, the three delta coalescers. |
| 5545–6690 | Notification handlers. |
| 6690–7215 | Server-request handlers. |
| 7215–7627 | Root terminal events, goal holds, generated-image embeds. |
| 7627–8256 | `finalizeCodexTurn`, stalled retries, capacity retries, `turn/completed`. |
| 8256–8893 | Goal commands, resume and unsubscribe, `startNativeTurn`, goal activation, MCP apps, service tier. |
| 8893–10358 | The runtime object: `ensureThread`, `resumeThread`, `startTurn`, `steerTurn`, `interruptTurn`, `rollbackThread`, `forkThread` and the rest. |

---

## 2. `packages/effect-codex-app-server`

### 2.1 Where the types come from

`ecas/scripts/generate.ts` writes three files under `ecas/src/_generated/`. Note 09 read lines 1–520. This pass read 520–972.

1. It lists `codex-rs/app-server-protocol/schema/json`, `json/v1` and `json/v2` through the GitHub contents API at ref `687a119f0fcaace47e1f1abcc77cec6c813fd6da` (16). Files named `codex_app_server_protocol.*` are skipped (633).
2. Each file's export name is the namespace in PascalCase plus the file name, for example `V2TurnStartParams` (610). Its local `definitions` become `<Export>__<Definition>` (747).
3. Overrides replace a definition before refs are rewritten (752): `DefinitionOverrides` (`PlanType` and `HookEventName` become plain strings; `MessagePhase` gains `partial_answer`), `CodexErrorInfo` gets every string enum opened to `string`, `ThreadItem`'s `imageGeneration` variant gains `fileId` and loses the required `result`, and `Account` gains a `GcpAccount` variant.
4. `$ref`s are rewritten to `#/components/schemas/<name>` (657). Nullable types are normalised and null defaults stripped.
5. `ManualSchemas` are added only if the name is still free (777).
6. `@effect/openapi-generator`'s `JsonSchemaGenerator` turns everything into Effect `Schema` code, sorted by name (790).
7. Method lists are regex-parsed from `schema/typescript/{ClientRequest,ClientNotification,ServerRequest,ServerNotification}.ts` (809–825). `thread/settings/update` is added by hand.
8. Response types are found by an override table (535), then by replacing `Params` with `Response`, then by `<PascalMethod>Response` (529).
9. `meta.gen.ts` gets method constants, `*ParamsByMethod` and `*ResponsesByMethod` interfaces, and schema maps (`CLIENT_REQUEST_PARAMS` and so on). `namespaces.gen.ts` groups exports by namespace. Then `vp fmt --write` runs (952).

The generated structs list their fields alphabetically. This matters for the wire, see 2.3.

### 2.2 Transport (`ecas/src/protocol.ts`, 586 lines)

- Each outbound message is `JSON.stringify` plus `\n` (107). Requests are `{id, method, params?}`, with `params` left out when undefined (557). Notifications are `{method, params?}` (571). Responses are `{id, result}` or `{id, error}` (149); `result` is left out when the handler returned `undefined` (156), so a request can be answered with `{id}` alone. There is no `jsonrpc` field.
- Request ids start at 1 and increase by one per request (173, 540). The pending map is keyed by `String(id)`.
- Inbound lines are split on `\n` with a trailing `\r` removed (474). A line longer than 128 MiB fails the stream (465). Blank lines are skipped (418).
- Routing order (409): an object with a string `method` and a number-or-string `id` is a request; a `method` without an `id` key is a notification; otherwise it must match `{id, result?, error?}`; anything else is a parse error that terminates the protocol. A message with a `method` and an `id` that is neither a number nor a string (`null`, say) is therefore not a request and not a notification, and ends the protocol unless it happens to pass as a response.
- Raw notifications and requests are also offered to sliding queues of 32 (168). Those queues are not used by the adapter. The Rust client does not have them.
- Server requests: at most 32 handlers run at once; the 33rd is answered with an "overloaded" error, message "Too many Codex requests are already active." (337). A handler that dies is logged and answered with an internal error (352). A handler's failure is answered with `fromAppServerError` (366). Handlers run in a `FiberMap` keyed by request id, so a second request with the id of one still running replaces it, and ids `1` and `"1"` are different keys (the pending map of outgoing requests, keyed by `String(id)`, does not tell them apart).
- `serverRequest/resolved {requestId}` removes that handler fiber before the notification is dispatched (395). Codex sends this when it settles a request itself, for example when the turn ends.
- Notifications are handled inline on the reading fiber (402): the next line is not read until the handler returns. This is what makes notification handling sequential.
- Termination (208): the first cause wins. Every pending request fails with it, the outgoing queue ends, request handlers are closed, and `onTermination` runs. When stdout ends, the protocol waits up to 250 ms for the process exit status (`EXIT_STATUS_GRACE`, 23) before reporting `CodexAppServerInputStreamEndedError`. A failed write waits the same way before reporting the write failure (232–249). The cause is claimed before it is classified (`terminationHandled`, 208), so a second failure during those 250 ms is ignored, while requests made during them still go to the queue: `terminationFailure` is set only afterwards.

### 2.3 Client (`ecas/src/client.ts`, 321 lines)

Read in the first part of this pass; the points that affect the adapter:

- `client.request(method, params)` encodes `params` through the generated schema and decodes the result. Encoding an Effect `Struct` writes its fields in the schema's order and drops keys the schema does not know. So a typed request goes out with keys in alphabetical order, with any patched fields after them, and loses unknown keys. The recordings confirm both: `turn/start` arrives as `approvalPolicy, approvalsReviewer, cwd, input, model, sandboxPolicy, summary, threadId, collaborationMode`, and a runtime policy's `sandboxPolicy.access` or `readOnlyAccess` never reaches the wire (`tool_call_read_only_on_request`, `command_output_streaming`).
- `V2TurnStartParams` is the generated struct with `collaborationMode`, `additionalContext` and `cyberAccessProgram` assigned on top (`client.ts:90`).
- `client.raw.request` and `raw.notify` skip the schema. Key order is the order the adapter built the object. The adapter uses raw requests for `thread/sample`, `thread/backgroundTerminals/terminate`, `thread/backgroundTerminals/list`, `thread/unarchive`, and some `thread/read` and `thread/resume` calls.
- Notification handlers are registered per method. Each notification's params are decoded with the generated schema; a payload that fails to decode is dropped with a warning, "Dropped a Codex App Server notification that failed to decode", given once per client for each pair of method and issue kinds (`warnedDecodeFailures`, 160), not once per frame and not once overall. Several handlers for one notification run one after another. A handler's failure is ignored (196).
- Server requests with no registered handler are answered `methodNotFound` (`_internal/shared.ts:83`).
- Methods that are not in the generated tables are not dropped: `handleUnknownServerNotification` and `handleUnknownServerRequest` (289–300) each register one function that receives the method and the raw params. Without one, an unknown notification is ignored (201) and an unknown request is answered `methodNotFound` (221).

### 2.4 `ecas/src/_internal/shared.ts` (91 lines)

`JsonRpcId` is number or string. `JsonRpcResponseEnvelope` is `{id, result?, error?: {code, message, data?}}`. `decodeOptionalPayload` and `encodeOptionalPayload` fail with "unexpected payload" when a method has no schema but a payload was given. `runHandler` maps handler errors through `fromAppServerError`.

### 2.5 What the schemas do with input they do not expect

Confirmed by running upstream's schemas under Node over every recorded frame and over 40 chosen payloads (`crates/talia-codex/codegen/oracle.mjs`; the results are in `crates/talia-codex/tests/fixtures/upstream-oracle.json`). This holds for decoding what Codex sends as much as for encoding what the adapter sends.

- **Unknown keys of a struct are dropped, silently, at every depth.** They are not an error and they do not reach the handler. 96 of the 2,570 inbound frames of the recordings lose keys this way: `thread.environments`, `thread.extra`, `thread.canAcceptDirectInput` and `thread.daybreakEnabled` (64 frames), `runtimeWorkspaceRoots`, `activePermissionProfile` and `multiAgentMode` (30), `threadSettings.multiAgentMode` (29), `availableDecisions` on command approval requests (3) and `initialTurnsPage` on `thread/resume` responses (2). An adapter that reads one of these from a typed payload reads nothing.
- **Three kinds of object keep what they do not declare**, because their schema has an index signature: `Config` and `AnalyticsConfig` (declared keys are still validated), and the response objects that declare no keys at all, such as the answer to `thread/name/set`.
- **A method outside the tables has no schema.** The four frames of `thread/backgroundTerminals/terminate` in the recordings (request and response, in `thread_rollback_to_stopped_turn` and `turn_interrupt_mid_tool`) are the only ones; the adapter sends them raw.
- **Absent and `null` are different.** A key that is optional but not nullable rejects `null`. A required nullable key rejects being absent: a `thread` without `projectId` fails to decode, which is why the replay adds it to old thread objects (19).
- **Unions come in two kinds.** Most are `anyOf`: the first member that decodes wins, so an image input with both `url` and `fileId` decodes as the first member and loses the other key. A few are `oneOf` (`getConversationSummary` params): a payload that matches two members is rejected.
- **A literal outside its list is an error**, for example an item of an unknown `type` or an unknown approval policy. The exceptions are the types the generator's overrides opened to plain strings (2.1, point 3).
- **Integers** must be integral and respect their minimum; `serverRequest/resolved` with a fractional `requestId` fails.
- The recorder's `emittedAtMs` beside `method` and `params` on inbound notifications is the only key in the recordings outside the message itself. The router does not look at it.

### 2.6 `ecas/src/_internal/stdio.ts` (148 lines) and `ecas/src/errors.ts` (380 lines)

- `makeChildStdio` (17): the protocol reads the process's stdout and writes its stdin. The end of stdout is held back until stderr has been read to its end or 250 ms have passed (`Stream.onEnd(stderrDrained)`, 24; `awaitDrained`, 117), so that the exit report can quote stderr.
- `makeStderrTail` (105) keeps the last 8,192 UTF-16 units of stderr (`appendStderrTail`, 63).
- `makeTerminationError` (126): an exit code, including 0, gives `CodexAppServerProcessExitedError {code, pid, stderr?}`. `stderr` is `stderrExcerpt(tail)` (71): the line that best explains the exit, at most 512 units, left out when empty. If reading the exit code fails, the result is `CodexAppServerTransportError {operation: "read-process-exit-status", pid, cause}`. **A process ended by a signal takes this second path**, not the first: Effect's spawner fails `exitCode` with "Process interrupted due to receipt of signal: 'SIGTERM'" (`NodeChildProcessSpawner.js:62`).
- `errors.ts` defines six errors: `CodexAppServerSpawnError`, `CodexAppServerProcessExitedError`, `CodexAppServerProtocolParseError`, `CodexAppServerTransportError`, `CodexAppServerInputStreamEndedError` and `CodexAppServerRequestError`. The request error's codes are -32601 (method not found), -32602 (invalid or unexpected payload), -32603 (internal) and -32001 (overloaded). `fromAppServerError` (286) passes a request error through and turns any other error into an internal error, "Codex App Server request handler failed for method '<method>'".

---

## 3. Process launch and `initialize`

### 3.1 Spawn (`layerAppServerClientFactory`, 2100–2170)

1. Environment: `codexAppServerEnvironment(env)` (`CodexProvider.ts:608`) puts `CODEX_INTERNAL_ORIGINATOR_OVERRIDE: "T3 Code"` first, then the given environment. `CODEX_HOME` is added when `settings.homePath` is set.
2. Binary: `settings.binaryPath || "codex"`.
3. Arguments: `resolveCodexAppServerArgs` (`CodexProvider.ts:868`) returns `codexAppServerArgs` (`codexLaunchArgs.ts:19`): `["app-server", "-c", "thread_unload_delay_secs=0", ...launchArgs]`. The `-c` pair is left out only when the launch args contain `--strict-config` and the probed CLI version is unknown or below 0.154.0.
4. The command is wrapped by `AgentScope.wrap({command, args, name: "codex", threadId, env, shared: true})` and spawned with `forceKillAfter` 2 s (1903). `portDiscovery.trackAgent` follows its ports. `env` is passed without `extendEnv` (2128–2133), and Effect's spawner merges `process.env` in only when `extendEnv` is true (`NodeChildProcessSpawner.js:153`), so the process gets exactly the environment of point 1 and nothing else from the server's own. Whether that environment was already built from `process.env` further up was not followed. The child is detached, so on POSIX it leads its own process group (`NodeChildProcessSpawner.js:78`); when the scope closes the group gets SIGTERM, and SIGKILL if it is still there after the 2 s (499–506).
5. The client is `CodexClient.layerChildProcess(handle, {logIncoming, logOutgoing, logger})`. The logger writes redacted frames (2008–2100); redaction covers `Bearer ...` strings, JSON strings, keys ending in `authorization`, `apikey`, `token`, `password` or `secret`, and every value under `env` and `http_headers`.

`createCodexAdapterV2` (2182) first resolves the Codex home layout and materialises a shadow home ("Failed to materialize the Codex shadow home."). The process is spawned in `openSession` (2299), once per provider session. The session id is `provider-session:provider-instance:<instanceId>:shared`, so one app-server serves every thread of an instance.

### Managed Codex: home and credentials

The home above is not a token store. `apps/server/src/provider/Drivers/CodexDriver.ts:175–193` routes `setupMode: "managed"` to `CodexManagedProvider`. Its runtime is resolved when a session opens (`apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts:2299–2325`). The managed configuration ignores the configured external binary and launch args. `provider/CodexInstallation.ts:257–309,377–414,441–539` (paths in this section are under `apps/server/src/` unless stated otherwise) prefers a supported local `codex` on the **host** PATH, then an already installed release under `<base>/tools/codex` selected by `active.json`. The bundled compatibility manifest accepts stable releases from 0.156.0 (`provider/model-manifest.json:1–25`).

- **Layout.** `provider/CodexManagedHome.ts:5–20` and `provider/Drivers/CodexHomeLayout.ts:11–81,186–481`: `homePath` or `~/.codex` is the shared home. An explicit `shadowHomePath` wins; otherwise the primary `codex` instance uses the shared home directly and other managed instances use `<state>/providers/codex/<instanceId>/shadow`. The overlay symlinks shared directories (`sessions`, `archived_sessions`, `sqlite`, `shell_snapshots`, `worktrees`, `skills`, `plugins`, `cache`, `logs`, `mcp-oauth-locks`, `thread-writer-locks`) and other existing shared entries (including `config.toml` and `.tmp` when present). `auth.json`, `auth.lock`, and `models_cache[.<partition>].json` stay private; `log`, `memories`, `tmp`, and `.DS_Store` are local. It rejects a symlinked shadow `auth.json` and ordinary conflicting files, repairs outdated links, and migrates a few local runtime locks when safe (it leaves live-looking writer locks alone). It never copies a broker token into `auth.json`.
- **Sign-in and storage.** `provider/CodexChatGptAuth.ts:37–116,286–333,539–807` uses OpenAI discovery and browser OAuth with a loopback callback, exchanging the code and verifying the ID token before saving. Without `chatgpt.tokens.use.direct`, it still saves the registration and session and then reports a sharing failure; it does not switch away from another active connection. `provider/ProviderCredentialStore.ts:8–24`, `auth/ServerSecretStore.ts:172–236`, and `config.ts:173–180`: secrets are raw JSON bytes in `<state>/secrets/provider-auth-<SHA256("<driver.length>:<driver><instanceId>")>.bin`, not SQLite. `codex-chatgpt` stores `{activeClientId, sessions}` (legacy: one credential object); `codex-chatgpt-registration` stores OAuth client registrations independently. Removing the active connection preserves other saved sessions and the reusable registration (`provider/CodexChatGptAuth.ts:396–451`).
- **Profile transfer.** `provider/CodexChatGptHandoff.ts:12–60` starts the same browser flow against an in-memory secret store, using the destination environment ID as the OAuth host identity. It sends `auth` snapshots until a terminal phase, replacing success with a `finished` profile. `provider/CodexChatGptAuth.ts:1090–1163` exports the active registration and credentials together. Import checks the issuer, sharing, expiry, signed identity and profile consistency, then stops the destination's sessions before saving under the credential lock. The registration's ID-token hint is never persisted.
- **Launch and delivery.** `provider/CodexManagedRuntime.ts:23–35,64–138`: first obtain a private broker endpoint and open the saved connection, then materialise the home and force `CODEX_HOME`. Drop `ACCESS_TOKEN`, `OPENAI_API_KEY`, `OPENAI_BASE_URL`, and `T3CODE_CODEX_LAUNCH_ARGS`. Spawn with provider ID `openai_token_sharing` (persisted in rollouts), the `/v1` responses and `/v1/models` endpoints, command-based auth, API-key model discovery on, multi-agent features and `agents.enabled` off. `provider/CodexProvider.ts:607–613` additionally defaults the process originator to `T3 Code`. The helper gets only a private socket/pipe path, instance ID, environment ID, and a SHA-256 profile selector of the launch record's `[clientId, subject, idToken ?? null]`. No bearer on the command line, in the environment, or in an app-server login call.
- **IPC and expiry.** `provider/CodexManagedTokenBroker.ts:20–32,105–208`, `provider/CodexManagedTokenProtocol.ts:6–24,31–76`, and `cli/managedChatGptToken.ts:21–46`: v1 newline-delimited JSON on a private Unix socket (Windows: named pipe), bounded connections/frames, environment and profile checked before returning `{"token": ...}`. The helper writes only the bare access token to Codex's auth-command stdout. Codex re-invokes it on a 30 s refresh interval (80 s command timeout); the server does not run a separate periodic renewal loop. Every access rereads the active record. A different profile stops old children getting credentials for a new sign-in. With at most 3 min left it tries to renew unless `earliestRefreshAt` is still in the future. A temporarily failing exchange uses the existing bearer only while valid. An expired gate refuses access until it opens; expiry without a refresh token and conclusive revocation clear the active session. Successful exchange must supply a rotated refresh token and bearer type; persist it even if the scope was withdrawn, then refuse use. Retain the original ID token so a renewal does not rebind the child. See `provider/CodexChatGptAuth.ts:196–232,451–537,839–931` and `provider/CodexChatGptSessionLock.ts:15–42` (in-process permit and compatible `.bin.lock` directory, cross-process, with stale/heartbeat/retry windows). A refresh exchange can invalidate the live refresh token even if its replacement is saved only in a copy.
- **Other providers.** `provider/ProviderHostLive.ts:73–89` exposes a generic credential store, but the managed token broker's access path constructs **only** `makeCodexChatGptAuth`. Claude's `homePath` is a `CLAUDE_CONFIG_DIR` override, not a shadow home or a broker (`provider/Drivers/ClaudeHome.ts:19–49`, `provider/Drivers/ClaudeDriver.ts:157–182,455–469`); it deliberately preserves `HOME` for native login/keychain access. No other driver calls the Codex broker.

### 3.2 `ensureInitialized` (2376–2438)

It runs once, behind a semaphore and a flag:

1. Request `initialize {clientInfo, capabilities}`.
   - `clientInfo` is `buildCodexInitializeParams().clientInfo` = `{name: "T3 Code", title: "T3 Code", version: <server package version>}` (`CodexProvider.ts:615`).
   - `capabilities` is `CODEX_CLIENT_CAPABILITIES` (362): `{experimentalApi: true, optOutNotificationMethods: ["turn/diff/updated"], extensions: {"io.modelcontextprotocol/ui": {mimeTypes: ["text/html;profile=mcp-app"]}}}`.
2. An error with code -32600 and message "Already initialized" counts as success, with no user agent.
3. A 30 s timeout (357) records the failure and fails the event queue with "Codex app-server did not answer initialize within 30 seconds." Later callers fail the same way.
4. The version is the first match of `/\/(\S+)/` in `userAgent`. If it parses, `compactionKeepsAdditionalContext` is true for 0.171 and later (or any major above 0).
5. The compatibility hook, if configured, may refuse the version; the advisory becomes `brokenRuntimeError`.
6. Send the notification `initialized` with no params.

It runs eagerly in `openSession` only when the compatibility hook is set (2440). Otherwise the first call that needs it runs it. In the recordings `initialize` is always the first frame and is followed directly by `initialized`.

### 3.3 Retirement and deadlines

- `retireAppServer(cause)` (2444) marks the server retired and fails the event queue with an `EventStreamError`. It runs when `client.awaitTermination` fails.
- `rejectIfRetired` fails new work with "Codex app-server was retired and accepts no new work."
- `withAppServerDeadline(method)` (2462) gives most requests 2 minutes (646). On timeout the server is retired and the call fails with "Codex app-server did not answer {method} within 2 minutes."

Every recording that ends with `runtime_exit` leaves the provider session in status `error` with `lastError` "The provider event stream closed unexpectedly: the provider process exited with code 0. Check the server logs for the provider's output, then retry the turn." The replay ends stdin, the protocol reports `CodexAppServerProcessExitedError({code: 0})`, the adapter retires, and orchestration records the failure (the summary text is in `packages/provider-core/src/server/failure.ts:60`). `queued_cancelled_while_active` has no `runtime_exit` and ends with the session `ready`. A replayer must reproduce this ending.

---

## 4. Session state

All of these live inside `openSession`. Keys are native ids unless stated.

| Cell | Line | Holds |
|---|---|---|
| `additionalContextByThread` | 2324 | Last `additionalContext` sent per thread, for restore after compaction. |
| `threadsAwaitingContextRestore` | 2325 | Threads that compacted. |
| `rateLimitSnapshot` | 2499 | Merged Codex rate limits. |
| `limitedTurnItems` | 2500 | Usage-limit failure turn item per provider thread, re-emitted when a reset time is learned. |
| `activeTurns` | 2510 | Context per native turn id. |
| `mcpStartupFailures`, `mcpSignIns` | 2512 | Per thread, per server. |
| `turnTokenUsageByThread`, `contextUsageByThread` | 2520 | Token accounting and compaction before/after counts. |
| `pendingRootTurns` | 2547 | Per thread: `{turnInput, hasPrompt?, startSent?}` for a `turn/start` in flight. |
| `turnWaiters` | 2556 | Deferred per native turn, resolved when it finalizes. |
| `subagentThreads` | 2557 | Child context per child native thread. |
| `subagentSelections` | 2558 | Model, effort and tier per native thread (root threads too). |
| `reroutedTurnModels`, `reroutedThreads` | 2560 | From `model/rerouted`. |
| `pendingSubagentTurns` | 2571 | `turn/started` of child threads seen before the child was registered. |
| `nextProviderTurnOrdinals` | 2574 | Per provider thread. |
| `providerRetries` | 2575 | Retry state per provider turn id. |
| `planIds` | 2576 | Allocated plan id per item key. |
| `pendingRuntimeRequests` | 2577 | Deferred per runtime request id. |
| `threadClosings` | 2578 | Deferred resolved by `thread/closed`. |
| `pinnedStdioMcpServers` | 2586 | Union of stdio MCP server names ever sent per thread. |
| `sessionApprovals` | 2594 | `{runtimeMode, kinds}` per thread: T3's own "accept for session" memory. |
| `appliedThreadNames` | 2600 | Last name sent with `thread/name/set`. |
| `settledTurns` | 2636 | Contexts kept after their turn because background work still runs. |
| `runningCommandItemsByTurn`, `runningDynamicToolsByTurn` | 2637 | Tracked running items. |
| `interruptingNativeTurns`, `userStoppedCommandItemIds` | 2640 | Interrupt state. |
| `unknownOutcomeCommandItemsByTurn`, `terminalizedNonCompletedNativeTurns`, `deferredRootTerminals`, `offeredContinuationItemsByTurn`, `finalAnswerItemIdsByTurn`, `completedFinalAnswerTextsByTurn` | 2665 | Terminal bookkeeping. |
| `imageTurns` | 2672 | Image generation per turn. |
| `turnTerminalizationPermit` | 2696 | Semaphore of 1, see 4.1. |
| goal cells | 2697–2712 | `goalsByNativeThread`, `rootProviderThreads`, `goalHolds`, `continuedRuns`, `capacityContinuations`, `goalActivations`, `goalStops`, `goalsPausedForWake`. |
| startup phase cells | 2767 | `appThreadByNativeThread`, `startingMcpServers`, `resumingThreads`. |

### 4.1 Serialisation

`turnTerminalizationPermit` is held by `turn/started`, `item/started`, `item/completed`, the goal notifications, `finalizeCodexTurn` (unless it is a capacity continuation), `settleExitedCommandItems`, `thread/closed` cleanup and parts of interrupt. Because notifications are also handled one at a time on the reading fiber (2.2), handlers never interleave with each other. They do interleave with request fibers such as `startNativeTurn` and `interruptTurn`.

### 4.2 Waiting for a context

Many handlers need the context of a native turn that may not be registered yet. `awaitRegisteredTurn` (3131) retries the lookup up to 1,000 times with `Effect.yieldNow` between tries and no timer. If the turn never appears, the notification is dropped. `resolveItemEventContext` (3149) first checks `settledTurns`.

`thread_rollback_to_stopped_turn` shows the consequence: the interrupted command's late `item/completed` with status `failed` arrives after its turn was finalized. No context is found, so the item stays `interrupted` in the projection.

---

## 5. Threads

### 5.1 Thread config (`codexThreadRuntimeParams`, 1771)

Returns `{cwd?, model?, config}`. `cwd` is `runtimePolicy.cwd`; `model` is the selection's model. `config` keys, in this order:

1. `CODEX_THREAD_CONFIG` (1735): `"tools.update_plan.enabled": true`, `mcp_optional_startup_grace_ms: 10000`, `"features.concurrent_reasoning_summaries": true`.
2. `model_reasoning_effort`, when an effort is known.
3. `"shell_environment_policy.set.T3CODE_THREAD_ID": <T3 thread id>`.
4. For each stdio MCP server in Codex's own config (`codexStdioMcpServerNames`, 1757: names without a dot whose `command` is a string): `"mcp_servers.<name>.env.T3CODE_THREAD_ID": <T3 thread id>`.
5. Only when a T3 MCP session exists:
   - each user MCP server as `"mcp_servers.<name>"`: stdio `{command, args, env}`, http `{url, http_headers, oauth?: {client_id, client_secret?}}` (1850);
   - `"mcp_servers.t3-code": {url, tool_timeout_sec: 3900, http_headers: {Authorization}, disabled_tools}`;
   - `"mcp_servers.t3-code-direct": {url, tool_timeout_sec: 3900, http_headers: {Authorization, <MCP_DIRECT_TOOLS_HEADER>: "1"}, enabled_tools, omit_tools_from: ["code_mode", "deferred"]}`.
6. `skills: {config: [{name, enabled: false}, ...]}` for disabled skills.

None of the recordings has an MCP session, so items 4 and 5 never appear in them.

### 5.2 `ensureThread` (8952)

1. `rejectIfRetired`, `ensureInitialized`.
2. In parallel: the T3 MCP session, `readStdioMcpServers(cwd)` and the model catalog. `readStdioMcpServers` (2475) calls `ensureInitialized` and then `config/read {cwd?, includeLayers: false}`. A failure gives an empty list.
3. `thread/start {...codexThreadRuntimeParams(...), threadSource}`. `threadSource` is `"subagent"` for a delegated-task thread (`isDelegatedTaskThread`) and `"user"` otherwise.
4. Pin the stdio server names; map the native thread to the app thread and report the startup phase.
5. Return `providerThreadFromCodexThread` (1120): id `derive.providerThread({driver: "codex", nativeThreadId})`, status `idle`, `firstRunOrdinal`/`lastRunOrdinal` null, `handoffIds` [], `nativeConversationHeadRef` null, `createdAt`/`updatedAt` from Codex's seconds.

Orchestration does not keep this id. In every recording the root provider thread id is `provider-thread:provider:codex:native-thread:pending%3Arun%3A...`, the `pending:<runId>` id orchestration reserved before the native thread existed (`Orchestrator.ts:8731`), and its `createdAt` is a test-clock time. Child threads keep the derived id.

Recorded order for a new thread: `initialize`, `initialized`, `config/read`, `thread/start`, then the first turn's `thread/name/set`, `config/read`, `turn/start`.

### 5.3 `resumeThread` (9007)

Used when a session reopens a thread it did not start.

1. Native thread id from the provider thread; app thread id from the input or the provider thread.
2. `readStdioMcpServers(runtimePolicy.cwd)`: `ensureInitialized`, then `config/read`.
3. Params `{threadId, excludeTurns: true, cwd?, model?, config}`. `config` has `model_reasoning_effort` only when an effort is resolved from the supplied model selection. Separately, `normalizeCodexThreadLoadModelSelection` (303–308) drops `reasoningEffort` when deciding if two selections require different loaded threads; `canReuseCodexContextUsage` (311–320) likewise ignores effort alone.
4. Goal updates are held while resuming. `reportingResume` (2805) reports startup phase `resume` before and clears it after.
5. `thread/resume` with the 2-minute deadline, through `resumeNativeThread` (8427):
   - an error matching `/\bsession \S+ is archived\b|\bcodex unarchive\b/i` is followed by raw `thread/unarchive {threadId}` and a second resume;
   - an error matching `/\bthread \S+ is closing\b/i` waits up to 10 s for `thread/closed` and resumes again;
   - success pins the stdio servers.
6. The result is the old provider thread with the session ids, status `idle`, the response's native id, unchanged `nativeConversationHeadRef`, and `updatedAt` from the response.
7. Errors: -32600 with "already has an active writer" becomes `ThreadInUseError` with `CODEX_THREAD_IN_USE_MESSAGE` (476); others become `ResumeThreadError`.

`withLoadedThread` (8768) retries any operation that failed with "thread not found:" after resuming with `excludeTurns: true` and runtime params without `cwd` and `model`.

### 5.4 Names, unload, archive, compaction, history injection

- `applyThreadName` (2601): `thread/name/set {threadId, name}` with a 10 s timeout. It is skipped when the same name was the last one sent on this session. A failure forgets the name so the next turn retries. A new session has an empty map: `thread_rollback_after_restart` sends `thread/name/set` again after the restart.
- `unloadThread` (around 9290): drops session approvals; `archive` sends `thread/archive {threadId}` and unpins; otherwise `unsubscribeNativeThread` (8457) sends `thread/unsubscribe {threadId}` and, unless the status is `notLoaded` (or `notSubscribed` with no pending close), waits for `thread/closed` if asked. Then active turns of that provider thread that were being interrupted are finalized as `interrupted`.
- `compactThread`: records a pending root turn and sends `thread/compact/start {threadId}`.
- `injectHistory`: `thread/inject_items {threadId, items: historyResponseItems(messages, context)}`. Error -32601 returns `false`.
- Context restore after compaction on Codex older than 0.171 (2332): `thread/inject_items` with, per entry, either `{type: "message", role: "user", content: [{type: "input_text", text: "<external_KEY>VALUE</external_KEY>"}]}` for untrusted entries or `{type: "message", role: "developer", ... "<KEY>VALUE</KEY>"}`. 10 s timeout; errors are logged.

---

## 6. Turn start

### 6.1 `startTurn` (9147)

1. A turn is a continuation when `restartContinuationOfRunId` is set or `resume` is true.
2. A `/goal` command that is not a continuation goes to `runGoalCommand` (section 16).
3. Otherwise: `rejectIfRetired`; refresh a paused goal if needed; `applyThreadName(nativeThreadId, appThread.title)`; then `startNativeTurn(turnInput, continuation ? [] : toCodexInput(message))`.

So the wire order is `thread/name/set` (only when the name changed), `config/read`, `turn/start`.

### 6.2 `toCodexInput` (4348)

- Text: the message text with skill mentions rewritten to `$name` (`codexSkillMentionText`, 576), with attachment paths appended by `providerMessageTextWithAttachmentPaths`. If non-empty it becomes `{type: "text", text}`. No `text_elements` key is sent.
- Then each native image attachment, read one at a time, as `{type: "image", url: "data:<mime>;base64,<data>"}`. The MIME type is sniffed from the bytes, falling back to the attachment's.
- Native selection is case-insensitive GIF, JPEG, PNG and WebP. Other attachments stay path-only; an unknown kind still gets the unavailable-path note. Files with existing extracted-text sidecars include both paths. The adapter does not add a byte limit of its own; note 12 covers upload limits.
- Errors: "Invalid attachment id '{id}'", "Failed to read attachment '{id}'." (reason `attachment_unreadable`), and, when nothing remains, "Turn requires non-empty text or attachments."

### 6.3 `startNativeTurn` (8477)

1. Map the native thread to the app thread; report a startup phase if new.
2. Read the MCP session and the model catalog.
3. `config/read {cwd: runtimePolicy.cwd, includeLayers: false}`, always, with a failure giving `undefined`. Its `model_reasoning_summary` feeds `summary`, and its stdio server names are compared with the pinned ones.
4. If a pinned stdio server is no longer configured, unsubscribe and resume the thread first (`excludeTurns: true` and runtime params without `cwd` and `model`).
5. Build params with `buildCodexTurnStartParams` (6.4).
6. Record `pendingRootTurns[thread] = {turnInput, hasPrompt: input.length > 0, startSent: false}` and store or clear `additionalContextByThread`.
7. Snapshot the active and settled turns, set `startSent`, send `turn/start` with the 2-minute deadline.
8. If the returned turn id belongs to an earlier turn of a different attempt, fail with "Codex returned a turn belonging to an earlier run. Stop the existing turn before retrying this message."
9. If `pendingRootTurns[thread]` is no longer this entry, `turn/started` already registered the turn; stop here.
10. Otherwise `registerRootTurn({...pending, nativeTurnId, startedAt: codexTimestamp(turn.startedAt), waitForNativeStart: turn.startedAt === null})`.
11. On exit the pending entry is removed, unless the start was sent and the fiber was interrupted.

`codexTimestamp(null)` (499) is `DateTime.nowUnsafe()`, the wall clock. Every `turn/start` response in the recordings has `startedAt: null`, and every turn was registered from that response, not from `turn/started`. That is why `providerTurns[].startedAt` is a real date in all 28 files and is listed in `volatile.json`. `turn/started` then only resolves `nativeStartReady`.

### 6.4 `buildCodexTurnStartParams` (949–1063)

Built in this order (the wire order is the schema's, see 2.3):

| Key | Value |
|---|---|
| `threadId` | native thread id |
| `input` | from 6.2, or `[]` for a continuation |
| `additionalContext` | see below; left out when empty |
| `cwd` | `runtimePolicy.cwd` |
| `model` | selection model |
| `summary` | `config.model_reasoning_summary` or `"auto"` |
| `approvalsReviewer` | from the runtime-mode table |
| `approvalPolicy` | runtime policy override, else the table |
| `sandboxPolicy` | runtime policy override, else the table; `extraRoots` are added to `writableRoots` for `workspaceWrite` |
| `effort` | selection option, else catalog default, else `codexDefaultReasoningEffortOverride(model)` (935) |
| `serviceTier` | selection option; left out when subscription sharing is on |
| `cyberAccessProgram` | the first valid program of the selection option and the model's default (924) |
| `collaborationMode` | `{mode: interactionMode, settings: {model, reasoning_effort?}}` |

Runtime-mode table (`codexRuntimeModeTurnDefaults`, 872):

| Runtime mode | `approvalPolicy` | `approvalsReviewer` | `sandboxPolicy` |
|---|---|---|---|
| `approval-required` | `untrusted` | `user` | `{type: "readOnly"}` |
| `auto-accept-edits` | `on-request` | `user` | `{type: "workspaceWrite"}` |
| `auto` | `on-request` | `auto_review` | `{type: "workspaceWrite"}` |
| `full-access` | `{granular: {mcp_elicitations: true, request_permissions: false, rules: false, sandbox_approval: false, skill_approval: false}}` | `user` | `{type: "dangerFullAccess"}` |

`additionalContext` entries, merged in this order:

- T3 context, only with a T3 MCP session: `buildCodexAdditionalContext({model, reasoningEffort, agentFeedback ?? "off"}, {browser ?? true, device ?? false, nativeSubagents: !subscriptionSharing})`;
- `t3_code_workspace: {kind: "application", value}` from the workspace instructions;
- each app-context note as `{key: {kind: "untrusted", value: text}}`.

### 6.5 `registerRootTurn` (3012)

1. If the native turn is already active, return.
2. If the thread's MCP startup tracking was open, clear it and report the startup phase.
3. `providerTurnId = derive.providerTurn({driver: "codex", nativeTurnId})` = `provider-turn:provider:codex:native-turn:<id>`.
4. Build the context: `nativeStartReady` deferred when waiting for the native start, `promptPending` when the turn has a prompt, projection thread/run/app thread from the input, `providerNodeId = itemParentNodeId = rootNodeId = turnInput.rootNodeId`, `subagent: null`.
5. A capacity continuation for this thread carries over its attempt count and retry, chains `continuedRuns`, and resolves its pending deferred with the new context.
6. Clear the thread's limited turn item, begin token usage, end session approvals if the runtime mode changed, add to `activeTurns`, remove the matching pending entry.
7. Emit `provider_turn.updated {threadId, providerTurn: {id, providerThreadId, nodeId: rootNodeId, runAttemptId: attemptId, nativeTurnRef: {driver, nativeId, strength: "strong"}, ordinal: providerTurnOrdinal, status: "running", startedAt, completedAt: null}}`.
8. Remember the root provider thread (may emit a goal update) and emit MCP startup failures (6.6).

### 6.6 MCP startup notices (2932)

For each failure not yet shown with the same message on this adapter: a `system_notice` turn item with id from native item `mcp-startup-failed:<providerTurnId>:<server>`, `nativeItemRef` strength `weak`, node the run root, status `completed`, title "MCP server {name} failed to start", the Codex error text as `message`, `mcpSignIn: {server}` when sign-in is needed, and test-clock times. `thread_rollback_to_stopped_turn` gets three identical `failed` notifications for `codex_apps` and stores one notice.

---

## 7. Steering (`steerTurn`, 9201)

1. Find the latest turn of the run; if a goal hold is pending, wait for its next turn.
2. Find the active context by provider turn id, or a starting capacity retry, and wait for a pending capacity retry. None: "Provider turn {id} is not active and cannot be steered."
3. Apply the service tier (`thread/settings/update {threadId, serviceTier}`, only without subscription sharing and when the option is set).
4. Build input. App-context notes whose value differs from what was sent become `{type: "text", text: "<external_KEY>TEXT</external_KEY>"}` and go first.
5. Register a pending steer under `clientUserMessageId = message.messageId` and emit `steer.updated {driver, threadId, runId, messageId, status: "pending"}`.
6. Send `turn/steer {clientUserMessageId, expectedTurnId: nativeTurnId, input, threadId}`. On error, a still-pending steer is removed and emitted as `completed`.
7. When Codex records the message, `item/started userMessage` carries `clientId`, and `markSteerRecorded` (2754) emits the steer again as `completed` with `atPromptStart: true`.

`message_steering` matches: the steer is sent before the first answer, and Codex records it as a second `userMessage` in the same turn after the first answer.

---

## 8. Model selection and reroute

- `thread/settings/updated {threadId, threadSettings}` clears the thread's reroute flag and stores model, effort and tier in `subagentSelections` (5753). This happens for root threads too.
- `model/rerouted {threadId, turnId, toModel}` stores the model for that turn and marks the thread rerouted (5765).
- `reportedTurnModel` (2563): the turn's rerouted model (consumed), else nothing if the thread is rerouted, else the thread's selection model. It becomes `providerTurn.model` and the model list of `turnTokenUsage`.
- `codex_model_reroute`: turn 1 stores `gpt-6-astra`; turn 2 has no `model` key and no `models` in its token usage, because no new settings arrived.
- `applyModelSelection` only applies the service tier.

---

## 9. Notification handlers (5545–6688, 8202)

| Notification | Line | Effect |
|---|---|---|
| `item/agentMessage/delta` | 5545 | Active context only (no wait); complete a pending provider retry; append to the 50 ms assistant coalescer. |
| `item/commandExecution/outputDelta` | 5559 | Active or settled context; emit `command_output.delta {threadId, itemId: derive.turnItemFromProviderItem(itemId), chunk: delta}`. |
| `item/reasoning/summaryTextDelta`, `item/reasoning/textDelta` | 5579 | `appendReasoning` with stream `summary`/`content` and the index. |
| `item/plan/delta` | 5586 | Wait for context; complete retry; append to the 400 ms plan coalescer. |
| `turn/plan/updated` | 5601 | Todo list (10.6). |
| `account/rateLimits/updated` | 5641 | Merge the snapshot; give limited items their reset time and re-emit them; report usage limits with `checkedAt` = now. |
| `thread/tokenUsage/updated` | 5692 | Context tokens; compaction "after" count; accumulate turn usage; emit `provider_turn.updated` with `tokenUsage` (9.1). |
| `thread/settings/updated`, `model/rerouted` | 5753 | Section 8. |
| `mcpServer/startupStatus/updated` | 5772 | Startup phase `mcp`; failure list with message `error.trim()` or "MCP server {name} failed to start."; a failure during an active turn emits a notice at once. |
| `mcpServer/oauthLogin/completed` | 5804 | Resolve the sign-in waiter. |
| `hook/completed` | 5813 | For a stopped run: `hookStopReason = "{eventName} hook{ (source)}: {reason}"`. |
| `turn/started` | 5829 | Under the permit. Active context: resolve `nativeStartReady`. Pending root turn: register it with `codexTimestamp(turn.startedAt)`. Goal hold: settle it and register the next turn. Root thread with an active goal or goal stop: fork `thread/goal/set {status: "paused"}` then `turn/interrupt`. Otherwise: a child turn (12.4). |
| `thread/goal/updated`, `thread/goal/cleared` | 5910 | Record the goal, emit `provider_thread.updated` if it changed, release a goal hold. |
| `error` | 5925 | Section 13.5. |
| `thread/closed` | 6103 | Resolve the closing waiter; drop pins; for settled turns of the thread, terminalize running commands as `interrupted` and release. |
| `item/autoApprovalReview/completed` | 6140 | A denial with a target item records "Auto-review denied this command: {rationale}" as that command's output. |
| `item/started` | 6153 | Section 10.1. |
| `item/completed` | 6312 | Section 10.2. |
| `turn/completed` | 8202 | Section 13.1. |

Notifications seen in the recordings and not handled: `configWarning`, `remoteControl/status/changed`, `account/updated`, `thread/started`, `thread/status/changed`, `thread/name/updated`, `item/reasoning/summaryPartAdded`, `thread/reverted`, `serverRequest/resolved` (used only by the protocol layer, 2.2).

### 9.1 Token usage (5692)

`contextUsageByThread.tokens = last.totalTokens` when it is a safe non-negative integer. If a compaction is recorded for this turn and every `last` field is 0, the compaction's `after` is set. Then `accumulateCodexTurnTokenUsage` and `provider_turn.updated` with `providerTurn.tokenUsage = codexProviderTurnTokenUsage(tokenUsage, now)` (321): `usedTokens = max(0, last.totalTokens)`, `maxTokens = modelContextWindow ?? null`, `inputTokens`, `cachedInputTokens`, `outputTokens`, `reasoningOutputTokens` from `last`, clamped at 0, `updatedAt` test clock. `runAttemptId` is the attempt for a root turn and null for a child.

---

## 10. Items

### 10.1 `item/started` (6153, under the permit)

Wait for the context; drop if none.

| Item type | Effect |
|---|---|
| `contextCompaction` | Compaction item `running` at `startedAtMs` (10.7). |
| `userMessage` | `promptPending = false`; complete the steer for `clientId`; in a child turn after the first, emit the user message (12.5). No root turn item: orchestration owns user messages. |
| `subAgentActivity` | Mark subagent usage; `registerSubagentActivity` (12.3). |
| anything else | Complete a pending provider retry; for non-reasoning items `resolveItemPosition(id, startedAtMs)`. |
| `fileChange` | Remember the change kinds; nothing emitted. |
| `agentMessage` | Remember phase and async delivery; a final answer (phase null or `final_answer`) is added to the final-answer set. Nothing emitted. |
| `imageGeneration` | Unless interrupting: tracked, emitted as running, background work `pending: true`. |
| `commandExecution` | Track if not completed (`{id, command, aggregatedOutput?, processId?}`); emit node and item; report the command as subagent progress. |
| `mcpToolCall`, `dynamicToolCall` | Track if running; emit; progress is the title or tool name. |
| `webSearch` | Track; emit running. |

Other types (`plan`, `reasoning`, `collabAgentToolCall`, review modes) only reserve a position.

### 10.2 `item/completed` (6312, under the permit)

1. `contextCompaction` marks the thread for context restore.
2. `subAgentActivity` or `collabAgentToolCall` in a turn already terminalized as not completed is ignored.
3. `subAgentActivity` of a kind other than `started` goes to `registerSubagentActivity` without a context. `collabAgentToolCall` other than `spawnAgent` goes to `updateSubagentStates`.
4. Resolve the context (settled allowed).

| Item type | Effect |
|---|---|
| `reasoning` | `completeReasoning` (10.5). |
| `contextCompaction` | Compaction `completed` at `completedAtMs`. |
| `userMessage` | Same as on start. |
| `commandExecution` | Skip if `thread/closed` already closed it. Clear tracking; consume the user-stopped and unknown-outcome flags; emit node and item (`sessionScoped: true` when the outcome was unknown). If the turn already settled, is a root turn, continuation requests are wired, the user did not stop it and no interrupt runs: offer one continuation per item (`delivery: "message_text"`, detail from `codexBackgroundCommandDetail`, outcome `completed` for exit 0, `null` when unknown, else `failed`). |
| `mcpToolCall`, `dynamicToolCall` | Clear tracking; an MCP app resource starts a capture (20 s); otherwise emit. |
| `fileChange` | Build (10.4) and emit. |
| `webSearch` | Emit completed. |
| `plan` | `planDeltas.complete` with the final text. |
| `collabAgentToolCall` `spawnAgent` | Mark usage; register children (12.2); update states. |
| `subAgentActivity` `started` | Mark usage; register. |
| `imageGeneration` | Unless interrupting: emit completed; remember the saved path; project images if settled. |
| `imageView` | Dynamic tool `view_image` with `{path}`, completed, plus `viewedImagePath`. |
| `agentMessage`, async with questions | A `user_input_request` with `nativeRequestId "async:{id}"`, `responseMode: "message"`, questions `{id: String(i), header: "Question", question: title, options: labels with description ""}`; emits node, item and `runtime_request.updated`. |
| `agentMessage` | Complete the coalescer with `item.text` (10.5). A child's final answer that was emitted becomes the subagent's `result`. |

### 10.3 Ids, positions and timestamps

- Node id: `derive.nodeFromProviderItem` = `node:provider:codex:native-item:<id>`. Turn item: `turn-item:provider:codex:native-item:<id>`. Message: `message:provider:codex:native-item:<id>`. Parts are joined with `:` after `encodeURIComponent` (`IdAllocator.ts`, `joinId`).
- `resolveItemPosition` (3561): the first time an item key is seen, `ordinal = providerTurnOrdinal * 100 + (positions so far) + 1` and `startedAt` = the given native time or now. Later calls return the stored values.
- Stored ordinals are not these. Orchestration renumbers turn items per run (`runOrdinal * 1_000_000 + n`, note 10). In `tool_call_restricted_granular` the file change reserves its adapter position before the approval, yet the projection orders the approval (1000004) before the file change (1000005): the stored order follows when orchestration first sees each item. This was observed, not traced in orchestration code.
- `startedAt` of commands, file changes, web searches, plans and assistant messages is the native `startedAtMs` (a 2026 date in the recordings). Reasoning skips the position on `item/started`, so it gets a test-clock `startedAt` on its first delta. `completedAt` and `updatedAt` are test-clock times, except where a turn's native `completedAt` is used (interrupted commands, 13.2 step 11). So an interrupted command can complete before it started: `turn_interrupt_mid_tool` stores `startedAt 2026-09-25T00:55:07.619Z`, `completedAt 2026-09-25T00:55:07.000Z`.

### 10.4 Artifact builders

All builders set `nativeItemRef: {driver: "codex", nativeId, strength: "strong"}`, `parentItemId: null`, `title: null` unless stated, `runtimeRequestId: null`, `checkpointScopeId: null`, `countsForRun: false`.

- **Assistant message** (4385): node kind `assistant_message`; message `{createdBy: "agent", creationSource: "provider", role: "assistant", text, attachments: [], streaming: !completed, createdAt: startedAt}`; turn item type `assistant_message` with `phase?`, `delivery: "async"?`, `messageId`, `text`, `streaming`. Status: discarded `cancelled`, interrupted `interrupted`, completed `completed`, else `running`.
- **Command** (4696): node kind `tool_call`; item type `command_execution` with `input: command`, `output?` (aggregated output, or the auto-review denial for a declined command), `exitCode?`, `toolNonExecutionKind: "declined"?`, and `completionWake: "always"` for a root turn when continuation requests are wired (4766). Every completed root command in the recordings has it; child commands and interrupted ones (built by `terminalizeRunningCommandItems`, 3307) do not.
- **File change** (4772): null when there are no changes. Item type `file_change` with `fileName` (first path), `changes: [{operation: kind.type, path: movePath ?? path, oldPath?}]`, and `diffStr`: the first diff as is for a single update, otherwise `codexFileChangePatch` (199). The patch writes `diff --git "a/<old>" "b/<new>"` with paths always quoted, a `--- /dev/null` or `+++ /dev/null` side for add and delete, and a synthetic `@@ -0,0 +1,N @@` or `@@ -1,N +0,0 @@` hunk. `tool_call_restricted_granular` shows the absolute path doubled with the prefix: `"a//home/..."`.
- **Web search** (4849): item type `web_search` with `patterns` when non-empty, deduplicated from `queries`, `action.query`, `item.query`, page URLs and find patterns (826).
- **Dynamic tool** (4908): item type `dynamic_tool` with the MCP or dynamic-tool projection (689): `toolName` `"server.tool"` or `"namespace.tool"`, `input: arguments`, `output?`.
- **Image generation** (4963): projected as dynamic tool `image_gen.imagegen` with title "Generate image".
- **Proposed plan** (5152): plan `{kind: "proposed_plan", status, markdown}`, node kind `plan`, item type `proposed_plan` with `planId`, `markdown`, `streaming`.
- **Todo list** (5264): plan `{kind: "todo_list", steps, explanation?}`, node kind `todo_list`, item type `todo_list`.
- **Approval request** (5339) and **user input request** (5441): section 11.

Plan ids come from `allocate.plan` (`IdAllocator.ts:449`): `plan:thread:<threadId>:provider:codex:run:<runId>:<uuid>`, cached per item key (4301). Under the harness the UUID comes from the seeded generator.

### 10.5 Text coalescers

`ProviderTextDeltaCoalescer` (note 08, 5.1) buffers deltas per key and flushes after the interval.

- **Assistant** (4566, 50 ms): on flush, a final-answer item that is still streaming is skipped if another final answer already completed in the turn or it is not the first final answer (`deferredStreamingUpdate`). A completed duplicate is skipped too. Emits node, then `message.updated` when completed and not discarded, then the turn item.
- **Reasoning** (4476, 50 ms): the key is `JSON.stringify([turnId, itemId, stream, index])`, and that whole string is used as the native item id for the node, turn item and position. Only `nativeItemRef` uses the real item id. Node kind `reasoning`, item type `reasoning`, no message. `completeReasoning` (4544) completes every summary and content part with the final text from the completed item. The projection ids look like `node:provider:codex:native-item:%5B%22<turn>%22%2C%22rs_...%22%2C%22summary%22%2C0%5D`.
- **Plan** (5227, 400 ms): emits node, `plan.updated` and turn item with plan status `active`. `completed` and `interrupted` come from the completion and from whether the turn was terminalized as not completed.

`finalizeCodexTurn` flushes all three for the turn (13.2 step 5).

### 10.6 Todo list (5601)

Steps are `{id: "step-<i+1>", text: step.step or "Step <i+1>", status}` (`inProgress` becomes `running`). The native item id is `turn-plan:<turnId>`, so one item per turn is replaced on each update. `completed: true` makes the node `completed` from the first update. Its position has no native time, so `startedAt` is the test clock (`todo_list`).

### 10.7 Compaction (6032)

Item type `compaction` with node id `ctx.providerNodeId` (no node event), titles "Compacting context", "Context compacted", "Context compaction failed" or "Context compaction stopped", `beforeTokenCount?`, and `afterTokenCount?` when completed.

---

## 11. Server requests (6690–7213)

Each handler builds artifacts, registers a pending deferred under `String(requestId)`, emits `node.updated`, `turn_item.updated` and `runtime_request.updated {threadId: node.threadId}`, waits, and removes the pending entry. `respondToRuntimeRequest` (9815) resolves it: "No pending Codex runtime request {id}.", "Codex user input request {id} requires answers.", "Codex {kind} request {id} requires an approval decision."

### 11.1 Approval artifacts (5339)

- The owner is the root ancestor context (`approvalOwnerCodexTurn`, 1630). Requests from child turns are owned by the root turn.
- `parentNodeId` is the top-level subagent's node, else the item's node.
- Position key `"{nativeItemId}:approval:{nativeRequestId}"`.
- `requestId = allocate.runtimeRequest({driver, providerTurnId: owner.providerTurnId, nativeRequestId})` = `runtime-request:provider:codex:provider-turn:<owner turn>:native-request:<id>:<uuid>`. In `subagent_v2_approval` the provider turn in the id is the root's, not the child's.
- Node id `node:runtime-request:<requestId>`, kind `approval_request`, status `waiting`, `runtimeRequestId: requestId`.
- Request `{id, nodeId, providerTurnId, nativeRequestRef: {driver, nativeId, strength: "strong"}, kind, status: "pending", responseCapability: {type: "live", providerSessionId}, createdAt, resolvedAt: null}`. "Provider thread {id} is missing a provider session id." when it has none.
- Turn item id `turn-item:runtime-request:<requestId>`, type `approval_request`, `requestKind`, `prompt?`, `reason?` (trimmed), `appName?`, `pushHooks?`, `options?`.

### 11.2 Handlers

| Request | Notes | Response |
|---|---|---|
| `item/commandExecution/requestApproval` (6690) | Full access with no explicit policy override and no network context is answered `{decision: "accept"}` with no events. A session allowance answers `acceptForSession`. `nativeRequestId = approvalId ?? itemId`; prompt is the command, then `cwd X`, then `network proto host` lines (250). | `{decision}`; `acceptAlways` is sent as `acceptForSession`, which also records the allowance. |
| `item/fileChange/requestApproval` (6773) | No full-access shortcut. Prompt lists the stored change kinds, sorted, as `add path`, `update path -> move`, plus `write <grantRoot>` (234). | Same, kind `file-change`. |
| `item/permissions/requestApproval` (6846) | Kind `file-change` for write, `file-read` for read, else `command` (765). | `{permissions: {}, scope: "turn"}` when not accepted, else `{permissions: requested, scope: "session" or "turn"}`. |
| `mcpServer/elicitation/request` (6908) | Unsupported shapes are cancelled. `nativeRequestId` is the `elicitationId` in url mode, else `mcp-elicitation:<server>`. Full access accepts unless the server is T3's own. | `toMcpElicitationResponse`. |
| `execCommandApproval`, `applyPatchApproval` (7015, 7089) | Legacy; context by conversation id without waiting. | `approved`, `approved_for_session`, `{denied: {rejection: "User declined the request."}}` or `abort`. |
| `item/tool/requestUserInput` (7158) | Questions normalised: `id` or `question-<i+1>`, `header` or "Question", `question` or "Choose an answer.", option `label` or "Option <j+1>", `description` or the label. | `{answers: {<native id>: {answers: [strings]}}}`. |

The context for the first three and the user-input request comes from `awaitActiveTurn`; without one they fail with "No active Codex turn context for approval turn X." (and similar).

`plan_questions` and the four approval recordings show the replies exactly: `{"answers": {"schema_preference": {"answers": ["Strict schemas (Recommended)"]}}}` and `{"decision": "accept"}`, followed by Codex's `serverRequest/resolved`.

---

## 12. Subagents

### 12.1 Shared registration (`registerSubagentThread`, 3917)

Inputs: parent context, child native thread, `nativeItemId`, `nativeToolCallId`, prompt, title, model, effort, ordinal, `emitInitialPrompt`.

1. A model with no stored selection stores one. An already registered child returns here.
2. Ids: `subagentNodeId = derive.nodeFromProviderItem(nativeItemId)`; `childRootNodeId` from `"<nativeItemId>:thread-root"`; `childThreadId = derive.subagentThread` (`thread:subagent:<16 hex>`, note 15); turn item ordinal from the parent's positions.
3. Child provider thread: derived id, parent's session, `appThreadId: childThreadId`, status `idle`, `forkedFrom: {providerThreadId: parent, providerTurnId: parent}`, test-clock times.
4. Task (`OrchestrationV2Subagent`): `origin: "provider_native"`, `createdBy: "agent"`, `nativeTaskRef` from `nativeItemId`, prompt, title, `model: reported ?? input.model`, `modelSelection` only when a selection was reported, status `running`.
5. Child app thread from `makeSubagentChildThread`, with the reported selection or the parent's selection with the child model and no `reasoningEffort`, and title from `subagentThreadTitle`.
6. Emit, in order: `app_thread.created`; the subagent node (kind `subagent`, `providerThreadId` = child, `nativeItemRef` from the **tool call id**); the child root node (kind `root_turn`, run null); `provider_thread.updated` for the child; with `emitInitialPrompt` and a prompt, the prompt as a user message with ids from `"<nativeItemId>:prompt"` and ordinal 100; the task as `running`; then any queued child `turn/started`.
7. If the task has no model, a forked `thread/read {threadId, includeTurns: false}`, else `thread/resume {threadId, excludeTurns: true}`, reads it with a 5 s timeout and stores the selection; errors are ignored (4157).

When the child finishes, `finalizeCodexTurn` re-emits the subagent node with `nativeItemRef` from `nativeItemId`, so the stored node has the native item id, not the tool call id.

### 12.2 First generation: `collabAgentToolCall` (4200, 4271)

- Only `tool: "spawnAgent"` with `receiverThreadIds` registers, on `item/completed`. For each receiver `i`: `nativeItemId "<item.id>:<childThreadId>"`, `nativeToolCallId item.id`, prompt `item.prompt ?? ""`, title null, model from a non-empty `item.model`, effort `item.reasoningEffort`, ordinal `i + 1`, initial prompt emitted.
- Other tools (`wait`, `resumeAgent`, `sendInput`) update states from `agentsStates`: `pendingInit` `pending`, `running`, `interrupted`, `completed`, `errored` `failed`, `shutdown` `cancelled`, `notFound` `failed`; a non-null `message` is the result.
- In `subagent` the spawn items carry `model: ""` on start and `"gpt-5.6-luna"` on completion, so the children get a selection with `reasoningEffort: medium`.

### 12.3 Second generation: `subAgentActivity` (4230)

- `kind: "started"`: needs a context. Ordinal = number of registered children with the same root + 1. `nativeItemId "<item.id>:<agentThreadId>"`, prompt "", title `agentPath` (for example `/root/say_hello`), model null, no initial prompt.
- `kind: "interrupted"` or `"completed"`: `emitSubagentTaskUpdate` with that status and no context.
- Other kinds are ignored.
- The task has no model, so 12.1 step 7 runs. Upstream's harness intercepts those reads (`withCodexReplayChildMetadata`, `CodexAdapterV2.testkit.ts:48`): any child `thread/read` with `includeTurns: false` or `thread/resume` with `excludeTurns: true` is answered `{thread: {id}, model: null}` without reaching the transcript. The model stays unknown: the subagent's `model` is null, the child thread shows the parent's model with `options: []`, and child provider turns have no `model`. A Rust replayer must answer those reads the same way.

### 12.4 Child turns (`emitSubagentProviderTurnStarted`, 3691)

1. Ignore a native turn already seen. Re-point the parent context to the parent thread's current active turn.
2. If any ancestor turn was terminalized as not completed, fork `turn/interrupt {threadId: child, turnId}` (10 s) and stop.
3. `providerTurnOrdinal = nextProviderTurnOrdinal(child provider thread, 1)`. `providerNodeId` is `childRootNodeId` for ordinal 1, else `derive.nodeFromProviderItem("<nativeTurnId>:thread-root")`.
4. Context with projection thread = child app thread, run null, the parent's input, and `subagent` set.
5. Emit the task `running` with `startedAt` (ordinal above 1 reopens it: progress cleared, run and parent node moved to the parent's current turn); `provider_thread.updated` for the child with status `active`; `provider_turn.updated` with `runAttemptId: null`; `node.updated` for the root node (kind `root_turn`, run null).

`turn/started` for an unknown child is queued in `pendingSubagentTurns` until registration (3843).

### 12.5 Messages in child threads

`emitSubagentUserMessage` (4640) only acts in a child turn with ordinal above 1: the `userMessage` item becomes a user message in the child thread with native `startedAt`. `subagent_continue` shows it: the second child turn's prompt is stored with `startedAt = completedAt = 2026-09-25T00:38:46.608Z`.

### 12.6 Task updates and wake (3599, 7627)

`emitSubagentTaskUpdate` keeps a settled status unless reopened, sets `completedAt` to the prior value, the given time, or now, and emits `subagent.updated` and a `subagent` turn item (ordinal = the registration position, `progress?`, `result`).

When a child turn finalizes: emit the child root node, the child provider thread as `idle`, the subagent node, the task with the turn's status and native `completedAt`, then maybe offer a wake to the parent: continuation requests wired, parent is a root turn, status `completed` or `failed`, parent turn not terminalized as not completed, no capacity continuation on the parent thread, and no active root turn on the parent's provider thread.

### 12.7 What the subagent recordings show

- Completion time depends on notification order. In `subagent_v2` the child's `turn/completed` comes before the parent's `subAgentActivity` `completed`, so the task's `completedAt` is the native time. In `subagent_v2_nested` the second and third levels get `subAgentActivity` `completed` first, so their `completedAt` is the test clock (`1970-01-01T00:00:00.002Z`), and the later `turn/completed` cannot change a settled status.
- `subagent_continue`: the second root turn's `resumeAgent` and `sendInput` start a second child turn. The task reopens, moves to run 2, and its turn item moves with it: ordinal 2000004 in run 2, with no item left at 1000004.
- `progress` is the last command a child ran (`/bin/bash -lc pwd` in `subagent_v2_nested`).

---

## 13. Turn completion

### 13.1 `turn/completed` (8202)

1. If the thread compacted and Codex is older than 0.171, fork the context restore (5.4).
2. Context from `activeTurns` without waiting; none means return.
3. Status is the native one, except `completed` while interrupting becomes `interrupted`.
4. `promptDropped` is true when the native status is `interrupted`, the prompt was still pending, and the turn's items have no `userMessage`.
5. Terminal input: status, `completedAt = codexTimestamp(turn.completedAt)`, `reportedAgentItemIds` (agent message ids in the turn, only when there are retried final answers), `promptDropped?`, `failureMessage` from `turn.error.message`, `failureErrorInfo`.
6. `retryCapacityFailure` (13.4) may take it; otherwise `finalizeCodexTurn`.

The two "prompt delivery after Stop" files in `extra/` reuse `turn_interrupt`. In the `false` variant the `userMessage` start and completion were removed from the transcript, and the stored provider turn has `promptDropped: true`.

### 13.2 `finalizeCodexTurn` (7627–8010)

Runs under the permit unless it is a capacity continuation. Returns whether it finalized.

1. If the active context for the turn is a different one, return false.
2. For a stalled provider retry, check it is still current and not interrupting; use its failure if no other.
3. Clear file-change kinds; take the provider retry. If there is one and this is not a continuation, emit the retry item with the terminal status (`interrupted` when a failed turn's retry belongs to another context).
4. A non-completed final turn adds every native turn of the run chain to `terminalizedNonCompletedNativeTurns`.
5. Discard a retried answer that was superseded and not reported; flush the three coalescers for the turn; drop its reasoning parts.
6. Running compaction items get the terminal status.
7. Project generated images; clear image work unless completed.
8. `holdsForGoal` = root, completed, and the goal is active or its activation was not stopped. `executedModel = reportedTurnModel`.
9. Completed provider turn `{id, providerThreadId, nodeId: providerNodeId, runAttemptId (root) or null, nativeTurnRef, ordinal, status, startedAt, completedAt, promptDropped?, turnTokenUsage: completeCodexTurnTokenUsage(...), model?}`. Emitted now unless held for a goal.
10. For a child turn: section 12.6.
11. `interrupted` or `failed`: terminalize running commands with that status at the turn's `completedAt`, and pending MCP app captures.
12. Unfinished web searches and dynamic tools get `interrupted`/`failed`, or `cancelled` after a completed turn.
13. Root and not a continuation: `emitOrDeferRootTerminal` (13.3).
14. Resolve the turn's waiter.
15. Keep the context in `settledTurns` when the turn completed and background work remains (running commands, MCP app captures, images, persistent dynamic tools).
16. Completed root turn, not a continuation, not held: fork `samplePromptSuggestion` (`thread/sample {threadId, expectedTurnId, prompt, effort: "low"}`, raw; only when enabled; errors swallowed).
17. A kept context releases what it can, and forks `settleExitedCommandItems` when commands still run (it lists live terminals and marks commands whose process is gone as `cancelled` with an unknown outcome).
18. Remove from `activeTurns`; resolve `nativeStartReady` and any pending capacity retry; flush deferred root terminals whose children have finished.
19. Drop tracking that is no longer needed.

### 13.3 Root terminal event (7215–7402)

`turn.terminal` without a failure: `{type: "turn.terminal", driver, providerThreadId, providerTurnId, runOrdinal: input.runOrdinal, status, failure: null, promptDropped?: true, reason?: hookStopReason, threadDisposition: "reusable"}`.

With a failure: `failureItemOrdinal` (position of `terminal-failure:<providerTurnId>`), `failureItemId?`, `status: "failed"`, `failure`, `retry?`, `retryStartedAt?`, `threadDisposition: "reusable"`. The failure reuses the turn's latest provider failure when message and code match, else `makeProviderFailure({message, code, class})`. A usage-limit failure gets `resetAt` from the rate-limit snapshot or the message; if none is known yet the event waits for `account/rateLimits/read` (5673), and the failure turn item is kept in `limitedTurnItems`.

`emitOrDeferRootTerminal` (7402): a failed root with running children emits with `childTurnsContinue: true`; a non-completed root with running children is deferred until they finish; a completed root held for a goal waits for the goal grace (16); otherwise emit.

### 13.4 Capacity retry (8056)

Only for a failed root turn whose code is `serverOverloaded` and whose message is not a bare `/compact`. Up to 5 attempts, delay `min(2000 * 2^(attempt-1), 30000)` ms. A retry item `running` is emitted with `retry: {attempt, maxAttempts: 5, retryDelayMs}` and message "Selected model is at capacity." when none is given. After the delay, the turn is finalized as a continuation and `startNativeTurn` runs again with empty input and ordinal + 1. Failure of the restart emits the retry item `failed` and the root terminal.

### 13.5 `error` notification (5925)

- `willRetry: false`: store the turn's latest failure: message (`additionalDetails` or `message`), code (`codexErrorInfoCode`), class (`usage_limit` for `usageLimitExceeded`, `rateLimitExceeded` or HTTP 429 after too many failed attempts; `transport_error` for stream or connection errors without an HTTP status; else `provider_error`).
- `willRetry: true`: streaming final answers become "awaiting replacement"; the retry state gets `attempt` (parsed from `n/m` in the message, or previous + 1) and `maxAttempts`; a retry item `running` is emitted with key `terminal-failure:<providerTurnId>`; `failStalledProviderRetry` is scheduled for the rest of `PROVIDER_RETRY_BUDGET_MS`. Any later item or delta completes the retry (2988). A stalled retry finalizes the turn as failed and sends `turn/interrupt` (8013).

---

## 14. Interrupt (`interruptTurn`, 9357–9815)

1. If the run's latest turn is a capacity retry still starting, wait up to 10 s for it: "Codex did not start the capacity retry within 10 seconds; Stop could not be delivered."
2. Resolve a goal stop target (pauses an active goal, settles a held turn).
3. Targets: the active turn with this provider turn id, its active and settled descendants, and goal turns. None: "Provider turn {id} is not active and cannot be interrupted."
4. Each target is marked interrupting and gets a completion waiter (shared with a Stop already waiting).
5. For each target in order: a pending capacity retry is finalized `interrupted` now; a turn still waiting for its native start waits up to 10 s ("Codex did not start the queued turn within 10 seconds; Stop could not be delivered."); a turn no longer active is skipped; otherwise `turn/interrupt {threadId, turnId}` and wait for the response.
6. Then, concurrently: terminate tracked terminals of running commands with a `processId` (`thread/backgroundTerminals/terminate {threadId, processId}`; if not terminated, page `thread/backgroundTerminals/list {threadId, cursor?}` and fail if the process is still listed), and wait up to 10 s (`CODEX_STOP_CONFIRM_TIMEOUT_MS`) for every target to finalize.
7. Confirmed: settle the lineage (late descendants are interrupted and finalized, settled targets have their commands, tools and captures marked `interrupted`), clean up, return.
8. Not confirmed: wait for the roots in the background and fail with `InterruptTimeoutError {timeoutMs: 10000}`.

`turn_interrupt_mid_tool` and `thread_rollback_to_stopped_turn` show the order: `turn/interrupt`, its response, `thread/backgroundTerminals/terminate` with the command's `processId`, then `turn/completed` with `interrupted` and `{"terminated": true}`. The command is stored as `interrupted` with no output and no exit code.

`turn_interrupt` (no command running) sends only `turn/interrupt`. The turn's items are `user_message`, `run_interrupt_request` and `run_interrupt_result`; the last two come from orchestration.

---

## 15. Rollback and fork

### 15.1 `rollbackThread` (10053)

1. Turns to drop: `resolveCodexRollbackTurns` (1316): for a `thread_start` target every terminal turn, for a `provider_turn` target the terminal turns after it. Goal control turns (no native turn ref) are not counted.
2. `nativeConversationHeadRef` becomes the target turn's native ref, or null.
3. Zero turns: return the provider thread with the new head and status `idle`. No frames are sent.
4. Interrupt running child turns of this provider thread (10 s: "Codex did not confirm stopping the thread's running subagents within 10 seconds; rollback was not applied.").
5. Raw `thread/read {threadId, includeTurns: false}`. `historyMode` must be `paginated` ("... legacy history, which Codex 0.156 cannot revert."). If the thread is not loaded: `config/read` and `thread/resume` (`excludeTurns: true`).
6. With a kept turn: `revertCodexThreadAfterTurn` (`CodexThreadRevert.ts:53`) pages `thread/turns/list {threadId, cursor, limit: min(n + 1, 100), sortDirection: "desc", itemsView: "summary"}` until it finds the kept turn, then `thread/revert {threadId, beforeTurnId: <oldest newer turn>}` (or `thread/read` if nothing is newer). It fails with "Turn {id} is not in Codex thread {id}." if the kept turn never appears.
7. Without one: `revertCodexThreadFromKnownTurns` pages with limit 100 and reverts before the oldest known turn found.
8. Drop the thread's token usage. Return `{providerThread: {..., nativeThreadRef, nativeConversationHeadRef, status: "idle", updatedAt}, messages: [], runtimeRequests: []}`.

`cursor: null` is sent on the first page.

Recordings:

- `thread_rollback`: `thread/read`, `thread/turns/list` (limit 2), `thread/revert` before the second turn, then the next turn's `config/read` and `turn/start`.
- `thread_rollback_after_restart`: the test advances the clock 31 minutes, the idle session closes (note 05, 30-minute timeout), and a new app-server starts: `initialize`, `initialized`, `thread/read`, `config/read`, `thread/resume`, `thread/turns/list`, `thread/revert`. The next turn then resumes the thread again (`config/read`, `thread/resume`), sends `thread/name/set` and starts. The replay matcher drops `cwd` and `model` from `thread/resume`, so the recording cannot confirm 15.1 step 5's params.
- `thread_rollback_to_stopped_turn`: the kept turn is the interrupted one; the stored `nativeConversationHeadRef` is its native id.

### 15.2 `forkThread` (10241)

1. `resolveCodexForkBoundary` (1265): if the boundary turn has a native id, `{lastTurnId: nativeId, rollbackTurnCount: 0}`, else the count of terminal turns after it.
2. `readStdioMcpServers(runtimePolicy.cwd)`.
3. `thread/fork {threadId, excludeTurns: true, lastTurnId?, cwd?, model?, config}`; archived means unarchive and retry.
4. A positive count: history mode check and `revertCodexThread` (pages by count, then `thread/revert`).
5. Return `providerThreadFromCodexThread` with `forkedFrom: {providerThreadId: source, providerTurnId?}`.

No recording in `verifier/expected/codex/` forks a thread.

---

## 16. Goals

`/goal` commands never reach Codex as turns (`runGoalCommand`, 8667). `thread/goal/get {threadId}` reads the goal; `show` replies "No goal is set." or `describeCodexGoal` ("Goal {status}: {objective}"); `clear` sends `thread/goal/clear`; `pause` sends `thread/goal/set {status: "paused"}`; `set` sends `thread/goal/set {threadId, objective, status: "paused"}` and then activates the goal with a turn whose input is "This thread's goal is already set. Do not call create_goal. Start working on it now: {objective}", followed by `thread/goal/set {status: "active"}`. Replies are a synthetic turn `goal-command:<attemptId>` with no native ref (8257).

After a completed root turn with an active goal, the terminal is held: if T3 has a pending wake for the thread the goal is paused at once, otherwise the adapter waits 5 s (`GOAL_CONTINUATION_GRACE`, 1220) for Codex to start the next goal turn. If it does, `turn/started` settles the held turn and registers the new one with ordinal + 1 in the same run.

The recordings contain `thread/goal/cleared` notifications but no goal commands.

---

## 17. Timers, buffering and clocks

| What | Value | Line |
|---|---|---|
| Assistant and reasoning coalescers | 50 ms | 335 |
| Plan coalescer | 400 ms | 337 |
| `initialize` | 30 s | 357 |
| Request deadline (most requests) | 2 min, then retire | 646 |
| Stop confirmation | 10 s | 190 |
| Queued-turn and capacity-retry start wait during Stop | 10 s | 9357 |
| `thread/name/set`, `thread/inject_items`, `thread/goal/set`, terminal terminate/list, child interrupt, `account/rateLimits/read`, closing wait | 10 s each | various |
| Child model read | 5 s | 4190 |
| Goal continuation grace | 5 s | 1220 |
| MCP app capture | 20 s | 644 |
| Capacity retry delay | `min(2000 * 2^(n-1), 30000)` ms, 5 attempts | 8056 |
| Process kill after | 2 s | 1903 |
| Exit status wait | 250 ms | `ecas/src/protocol.ts:23` |
| Server request handlers | 32 at once | `ecas/src/protocol.ts:20` |
| Context lookups | 1,000 `yieldNow` retries, no timer | 3131 |

Clocks:

- Test clock (`DateTime.now`): session `createdAt`/`updatedAt`, `completedAt` and `updatedAt` of most items, token usage `updatedAt`, positions without native time.
- Native seconds through `codexTimestamp`: provider turn `completedAt`, child turn start, provider thread times from Codex.
- Native milliseconds: `startedAtMs` and `completedAtMs` of items.
- Wall clock: `codexTimestamp(null)`, which in practice is every root turn's `startedAt`.

The replay feeds inbound frames with their `afterMs` delay, if any (`ecas/src/replay.ts:448`). None of the Codex recordings uses `afterMs`.

---

## 18. Literal strings that reach stored state or the wire

| String | Where |
|---|---|
| `"T3 Code"` | `clientInfo.name`, `clientInfo.title`, `CODEX_INTERNAL_ORIGINATOR_OVERRIDE` |
| `"io.modelcontextprotocol/ui"`, `"text/html;profile=mcp-app"`, `"turn/diff/updated"` | `initialize` capabilities |
| `T3CODE_THREAD_ID`, `t3-code`, `t3-code-direct`, `code_mode`, `deferred` | thread config |
| `"auto"`, `"user"`, `"auto_review"`, `"untrusted"`, `"on-request"` | `turn/start` |
| `"subagent"`, `"user"` | `threadSource` |
| `"low"`, `CODEX_PROMPT_SUGGESTION_PROMPT` (360) | `thread/sample` |
| `mcp-startup-failed:<turn>:<server>`, "MCP server {name} failed to start" | system notice |
| `turn-plan:<turnId>`, `step-<n>`, "Step <n>" | todo list |
| `terminal-failure:<providerTurnId>[:<n>]` | failure and retry item keys |
| `<item>:<childThread>`, `:thread-root`, `:prompt`, `<turn>:thread-root` | subagent ids |
| `<item>:approval:<request>`, `async:<id>`, `mcp-elicitation:<server>` | request keys |
| `goal-command:<attemptId>`, `generated-image-message:<itemId>` | synthetic items |
| "Compacting context", "Context compacted", "Context compaction failed", "Context compaction stopped" | compaction titles |
| "Generate image", `image_gen`, `imagegen`, `view_image` | image tools |
| "Auto-review denied this command: {rationale}" | declined command output |
| "Background command completed{ (exit N)}: {cmd}" + "\n\nOutput tail:\n{tail}"; "Subagent {status}: {label}" + "\n\nResult:\n{result}" | continuation details (580, 608) |
| "User declined the request." | legacy denial |
| "Question", "Choose an answer.", "Option <n>", `question-<n>` | user-input defaults |
| `CODEX_THREAD_IN_USE_MESSAGE` (476) | `ThreadInUseError` |

---

## 19. Reading the recordings: what the matcher hides

`ecas/src/replay.ts` compares each outbound frame with the next `expect_outbound` entry after normalising both (167–308). A recording is therefore not an exact picture of the wire:

- Key order is ignored (`stableStringify`, 140).
- `initialize`: `clientInfo.version` is ignored.
- `turn/start`: `approvalPolicy` `"never"` or the full-access granular object is removed; a `dangerFullAccess` sandbox is removed; `collaborationMode.settings.developer_instructions` is set to a placeholder on both sides. Most recordings were made when full access sent `"never"`.
- `config/read`: `cwd` is removed.
- `thread/start`, `thread/resume`, `thread/fork`: `cwd`, `model`, every `mcp_servers*` key, `shell_environment_policy.set.T3CODE_THREAD_ID` and the transcript's `recorderThreadConfigKeys` are removed; `threadSource: "user"` is removed from `thread/start`. The recordings have no `threadSource`.
- Strings starting "Context handoff (" have their summary masked.
- Inbound: `item/started` without `startedAtMs` gets 0, `item/completed` without `completedAtMs` gets 0, approval requests without `startedAtMs` get 0, `requestUserInput` without `isBlocking` gets `true`, and old thread objects get `sessionId` and `projectId`.
- Inbound frames carry keys the client's schemas drop (2.5), so what a handler sees is less than what the recording shows.
- Matching is strictly in order, including request ids. An unexpected outbound frame fails the replay. The harness also answers child-thread model reads itself (12.3).

### 19.1 Per-recording check

| Recording | Agrees with the code | Notes |
|---|---|---|
| `simple`, `multi_turn`, `queued_turn` | yes | Frame order 5.2 and 6.1. `thread/name/set` only before the first turn. The queued second turn is held by orchestration; the adapter sees an ordinary `turn/start` after `turn/completed`. |
| `queued_cancelled_while_active` | yes | The queued run is cancelled in orchestration; the adapter sends nothing for it. No `runtime_exit`, so the session stays `ready`. |
| `codex_model_reroute` | yes | Section 8. |
| `message_steering` | yes | Section 7. |
| `plan_questions` | yes | 11.2. `collaborationMode.mode` is `plan`. |
| `proposed_plan` | yes | Plan item `startedAt` is native, `completedAt` test clock. |
| `todo_list` | yes | 10.6. |
| `web_search` | yes | `patterns` from `action.query`. |
| `command_output_streaming` | yes | Recorded on Codex 0.157.0, the only one not on 0.156.1. Four `outputDelta` frames become `command_output.delta`; the item keeps the aggregated output and `completionWake`. |
| `tool_call_*` (3) | yes | Policy overrides reach the wire minus keys the schema drops (2.3). |
| `turn_interrupt`, `turn_interrupt_mid_tool`, `extra/*Stop_received*` | yes | Section 14 and 13.1. |
| `thread_rollback*` (3) | yes | 15.1. |
| `subagent`, `subagent_continue` | yes | 12.2, 12.7. |
| `subagent_v2*` (4) | yes, given the harness stub | 12.3, 12.7, 11.1. |
| `extra/persists_recorded_Codex_snapshots...` | not checked in detail | Reuses `multi_turn`. |

Things the recordings show that the code alone did not explain:

1. Root provider thread ids and `createdAt` come from orchestration's `pending:<runId>` reservation, not from the adapter (5.2).
2. Stored turn-item ordinals follow orchestration's first sight of each item, not the adapter's position (10.3).
3. Every root turn's `startedAt` is the wall clock, because the `turn/start` response always registered the turn first (6.3).
4. The final session status is `error` with the "event stream closed unexpectedly" message whenever the transcript ends with `runtime_exit` (3.3).
5. Child model reads are answered by the test harness, not the transcript (12.3).

---

## 20. Corrections to note 09

| Note 09 said | Correct |
|---|---|
| Runtime-mode table without a reviewer column; reviewer only for `auto` | Every mode sends `approvalsReviewer`: `user`, except `auto_review` for `auto` (6.4). |
| Thread config list | Order and contents in 5.1, including `model_reasoning_effort` and the per-stdio-server `T3CODE_THREAD_ID`. Every `thread/start`, `thread/resume`, `thread/fork` and `turn/start` is preceded by `config/read`. |
| Full access accepts command approvals "unless it carries network context" | Also only when the runtime policy has no explicit approval or sandbox override. |
| "a background-terminals list method *(name inferred)*" | `thread/backgroundTerminals/list {threadId, cursor?}` returning `{data: [{processId}], nextCursor}`. |
| Open question 2 (`thread/sample` params) | `{threadId, expectedTurnId, prompt, effort: "low"}`, raw. Answered. |
| Open question 5 (interrupt) | Covered in section 14. |
| "`userMessage` → user, or a recorded steer" | A root `userMessage` produces no turn item; it clears `promptPending` and completes a steer. Only a child turn after the first emits a user message. |
| "Subagents: ... model is read with `thread/read` or `thread/resume`" | Only when the spawn did not name a model (always for the second generation), with a 5 s timeout. The test harness answers these reads itself. |
| "Fixtures were recorded on 0.156.1" | `command_output_streaming` was recorded on 0.157.0. |

Note 09 has been edited to match.

---

## 21. Traps

1. **Schema encoding is part of the wire.** Typed requests lose unknown keys and are written in schema order. A port that sends a policy object verbatim sends keys Codex 0.156 never saw (2.3).
2. **Notifications are sequential, requests are not.** The `turn/start` response and the following `turn/started` race; the code handles both orders (6.3, 9).
3. **Late item events are dropped** once a turn is finalized and not kept as settled (4.2).
4. **Reasoning ids are JSON arrays** URL-encoded into the id (10.5).
5. **The file-change patch quotes absolute paths with `a/` and `b/` prefixes**, giving `a//home/...` (10.4).
6. **`completedAt` can precede `startedAt`** for interrupted commands (10.3).
7. **Approval request ids belong to the root turn** even when a child asked (11.1).
8. **A rollback of zero turns sends nothing** (15.1).
9. **`thread/name/set` is per session**, so a restarted session sends it again (5.4).
10. **The same failed MCP server notice appears once** per adapter, however many times Codex reports it (6.6).

---

## 22. Coverage: exactly what was read

**Read in full, line by line:**

- `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts` lines 1–10360. Note 09 had read 186–555, 740–1140, 1346–1480, 1714–2532, 5540–6380, 6600–7220, 8195–8800, 8893–9362 and 10019–10360; this pass read every line, those ranges included.
- `apps/server/src/provider/CodexThreadRevert.ts` 1–127.
- `packages/effect-codex-app-server/src/protocol.ts` 1–586, `src/client.ts` 1–321, `src/_internal/shared.ts` 1–91, `src/_internal/stdio.ts` 1–148, `src/errors.ts` 1–380, `src/protocol.test.ts` 1–624, `src/client.test.ts` 1–306, `src/_internal/stdio.test.ts` 1–159, `test/fixtures/codex-app-server-mock-peer.ts` (the last six for the Rust client, task W4), `src/replay.ts` 1–60 and 138–582, `scripts/generate.ts` 1–972 (1–520 in the first pass, 520–972 in this one).

**Read in part:**

- Effect's `@effect/platform-node-shared` `NodeChildProcessSpawner.js`: the handling of `env`, `detached`, `forceKillAfter` and signal exits only.
- `apps/server/src/provider/CodexProvider.ts` 600–635 and 860–930; `apps/server/src/provider/codexLaunchArgs.ts` 16–40.
- `packages/provider-core/src/server/IdAllocator.ts` 255–330, 393–412, 446–460.
- `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.testkit.ts` 48–150.
- `packages/effect-codex-app-server/src/_generated/schema.gen.ts`: `ClientRequest__SandboxPolicy` (16943–16986) and the field list of `V2TurnStartParams` (56341).
- `apps/server/src/orchestration-v2/Orchestrator.ts`: grep for `pending:` only.
- All 28 files in `verifier/expected/codex/` and `extra/`: transcripts outlined in full, projections queried for provider turns, sessions, threads, subagents, nodes, turn items, runtime requests and plans.

**Not read:**

- Helper modules the adapter imports, beyond their call sites: `ProviderTextDeltaCoalescer.ts` (see note 08), `CodexTurnTokenUsage.ts`, `CodexDeveloperInstructions.ts`, `CodexMcpElicitation.ts`, `CodexToolPresentation.ts`, `codexUsageLimits.ts`, `CodexManagedRuntime.ts`, `CodexManagedErrors.ts`, `CodexHomeLayout.ts`, `subagentProjection.ts`, `promptSuggestion.ts`, `handoffBudget.ts`, `mcpApp*`, `failure.ts` (one line seen).
- The generated files beyond the two excerpts, as text. Their schema objects were walked by program to generate the Rust types and to produce 2.5.
- Orchestration's handling of the adapter's events, including `TurnItemPositionStore.ts` (see note 10).

**Not confirmed:**

- Whether `registerRootTurn` takes the permit; the race in 6.3 is described from the call sites, and the recordings show only one outcome.
- How orchestration orders turn items (10.3) and turns `childTurnsContinue` into run state.
- The fork path (15.2), goals (16), capacity and provider retries (13.4, 13.5), MCP apps, images, permissions, elicitations and the legacy approvals have no recording; they are described from code only.
