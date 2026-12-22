> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 8/34 (23%) of cited lines unchanged, 19% churn in cited files ([drift table](drift.md)). Corrected only in what is listed here; line numbers are the old ones.
>
> At the pin: 102 tools are registered, not 100. `Adapters/ClaudeAdapterV2.ts` and `CodexAdapterV2.ts` are now `ClaudeAdapter.ts` and `CodexAdapter.ts`. Who is listed a tool also depends on thread groups (Labs), on links being allowed and on the forge of the project. The current list with every condition is `crates/talia-mcp/data/tools.json`.

# The MCP server: transport, sign-in, tools, state

- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-08; behaviour recorded the same day from upstream's own code ([`verifier/expected-mcp/`](../../verifier/expected-mcp/README.md))
- Scope, read in full: `mcp/OrchestratorMcpService.ts` (4197 lines), `mcp/McpSessionRegistry.ts`, `mcp/McpInvocationContext.ts`, `mcp/McpToolExposure.ts`, `mcp/McpClientInput.ts`, `mcp/advertisedJsonSchema.ts`, `mcp/delegatedTaskModes.ts`, `mcp/toolkits/orchestrator/handlers.ts`, `mcp/toolkits/message/handlers.ts`, `mcp/toolkits/toolSearch/tools.ts`, `packages/contracts/src/orchestratorMcp.ts` (1112 lines), `packages/provider-core/src/server/mcpSession.ts`.
- Read in part: `mcp/McpHttpServer.ts` 204, 236–476, 1153–1275, 1343–1390, 1540–1955; `mcp/McpToolAccess.ts` up to the routing of forwarded calls (about 430 of 532 lines); `mcp/threadAccess.ts` 20–317; `orchestration-v2/ProviderSessionManager.ts` 555–900, 2170–2200, 3715–3745; `orchestration-v2/RunExecutionService.ts` 2280–2300, 2388; `orchestration-v2/ThreadManagementService.ts` 640–1108, 1800–1930; `orchestration-v2/Adapters/ClaudeAdapterV2.ts` 3040–3170, 14822–14850, 16773–16807; `orchestration-v2/Adapters/CodexAdapterV2.ts` 1744–1875; `scheduledTasks/ScheduledTaskService.ts` (the id helpers, `upsert`, the firing path, startup recovery); `packages/provider-core/src/server/McpProviderSessions.ts` 255–322; `packages/shared/src/toolOutput.ts`; Effect 4.2.0 `ai/McpServer.ts` 2900–2985 and `ai/internal/mcpProtocol/v2025_06_18.ts` 120–304.
- Not read: the handlers of the other toolkits (thread, project, worktree, attachment, environment, pull requests, issues, preview, device, html, theme, feedback, workflow), `McpClientOAuth.ts`, `McpGateway*.ts`, `AcpMcpStdioBridge.ts`, `McpWebhookTransport.ts`, `PreviewAutomationBroker.ts`, `peer/` (linked environments), and Effect's `McpServer.ts` outside the lines above.
- Pass: first pass on the MCP server. [Note 14](14-boot-mcp-feature-triage-memory.md) had its outline; this note replaces that outline's tool list and corrects three of its statements (section 7).

All paths are relative to the upstream repo root. Server source is `apps/server/src/` unless another path is given, and a bare line number means `mcp/OrchestratorMcpService.ts`. **"Recorded"** marks what upstream's code produced in the MCP key; the file is named. **"Not confirmed"** items are collected in section 8.

The tool list with every description is in [23-mcp-tool-catalogue.md](23-mcp-tool-catalogue.md). The build order for talia is in [docs/design/mcp.md](../design/mcp.md).

## Summary

- **`/mcp` is one HTTP endpoint that takes `POST` and `DELETE`.** It speaks two protocol versions. `2025-06-18` has sessions (`Mcp-Session-Id`); `2026-07-28` has none. It serves tools only: `resources/list` and `prompts/list` answer empty.
- **A provider process signs in with a random bearer token that lives in memory.** The session manager issues one per thread when it opens or attaches the thread's provider session, and hands it to the adapter, which puts it in the provider's MCP configuration under the server name `t3-code`. Nothing about it is in the database. The auth sessions of device type `bot` are a different thing: outside MCP clients and linked environments.
- **100 tools are registered; a Claude thread is listed 91.** Listing depends on who calls: a tool the caller is not listed cannot be called either. The person's day used eight of them, 62 calls of 80.
- **A tool call is an ordinary command dispatch with a derived id.** `delegate_task` sends `delegated_task.request` with the id `command:mcp:<provider session id>:delegate-task:<key>`, and the task id and child thread id are derived from that id. The key is the caller's `clientRequestId` or a fresh UUID. A repeat with the same key returns the same result and stores nothing (recorded).
- **Three tools of the eight send no command.** `send_to_user` only returns its argument; the message shows because the provider reports its own tool call as a turn item. `t3_background_wait` marks ids in the Claude adapter's memory. `schedule_task` writes a row in `scheduled_tasks`.
- **What must exist first is the delegation part of the core, not the HTTP part.** The transport, sign-in and five of the eight tools need only what talia has or can add in small steps. `delegate_task`, `t3_thread_send` to a busy thread, `task_cancel` and the delivery of a result need `delegated_task.request`, queueing, steering and the continuation worker, none of which is built (section 5).

## 1. Transport and sign-in

### 1.1 The route

`layerMcpTransport` (`McpHttpServer.ts:1657–1665`) is Effect AI's `McpServer.layerHttp` with:

| Option | Value |
|---|---|
| `name` | `"T3 Code"` (a wire literal: it is `serverInfo.name`) |
| `version` | the server package's version; `0.1.14` at the pinned commit (recorded) |
| `path` | `MCP_HTTP_PATH`, `/mcp` |
| `protocols` | `[McpProtocol.v2025_06_18, McpProtocol.v2026_07_28]` (line 204) |
| `allowSessionTermination` | `true` |
| `maxSessions` | not set, so Effect's default: 10,000 sessions in memory; at the limit `initialize` evicts the least recently used idle ones. The library's documentation says the layer has no time-based session expiry (`McpServer.ts` 2908–2913, 2933–2936). |

The auth middleware (section 1.3) wraps the route. `GET` answers 405 with `allow: POST, DELETE` (recorded).

### 1.2 Protocol and methods

Recorded in `wire/session-2025-06-18.json`, `wire/errors-2025-06-18.json` and `wire/stateless-2026-07-28.json`. Bodies are JSON-RPC 2.0, one message per `POST`.

**`2025-06-18`, with a session.**

| Request | Answer |
|---|---|
| `initialize` | 200, `content-type: application/json`, headers `mcp-session-id` and `mcp-protocol-version: 2025-06-18`. Result: `{"protocolVersion":"2025-06-18","capabilities":{"logging":{},"tools":{"listChanged":true},"completions":{}},"serverInfo":{"name":"T3 Code","version":"0.1.14"}}`. An offered version the server does not know (`2099-01-01`) gets the same answer. |
| `notifications/initialized` | 202, empty body. An empty 200 from the library is rewritten to 202 (`normalizeMcpHttpResponse`). |
| `ping` | `{"result":{}}` |
| `tools/list` | `{"tools":[…]}` in a fixed order (section 2.1). No paging was seen: 91 tools came in one answer. |
| `tools/call` | section 1.5 |
| `resources/list`, `prompts/list` | `{"resources":[]}`, `{"prompts":[]}` |
| `DELETE /mcp` with the session id | 204. The session is gone: the next request with that id gets the 404 below. |

Every request after `initialize` carries `mcp-session-id`. The library also registers `logging/setLevel`, `completion/complete`, `resources/templates/list`, `resources/read`, `resources/subscribe`, `resources/unsubscribe`, `prompts/get` and the notifications `cancelled`, `progress` and `roots/list_changed` (`v2025_06_18.ts` 120–304); none was called.

**`2026-07-28`, without a session.** Each request names its method in the `mcp-method` header and carries the client's identity in `params._meta` (`io.modelcontextprotocol/protocolVersion`, `…/clientCapabilities`, `…/clientInfo`); a `tools/call` also sends `mcp-name`. Every result carries `_meta["io.modelcontextprotocol/serverInfo"]` and `resultType: "complete"`. `server/discover` answers `{"supportedVersions":["2025-06-18","2026-07-28"],"capabilities":{"logging":{},"completions":{},"tools":{"listChanged":true},"extensions":{"io.modelcontextprotocol/events":{}},"events":{}},"ttlMs":0,"cacheScope":"private",…}`. The tool list is the same 91.

**Errors.** All recorded.

| Case | Status | Body |
|---|---|---|
| No `mcp-session-id` on a request that needs one | 400 | `-32600` `MCP-Session-Id header is required; send initialize to start a session` |
| A session id that was ended or never issued | 404 | `-32600` `Unknown or expired MCP-Session-Id; send initialize without an MCP-Session-Id header to start a new session` |
| A batch (a JSON array) | 400 | `-32600` `JSON-RPC batches are not supported; send each message in its own POST request` |
| A body that is not JSON | 200 | `{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error","_tag":"ParseError"}}` |
| An unknown method | 200 | `-32601` `Method not found: no/such_method` (sessionless: 404, with `_tag: "MethodNotFound"`) |
| Sessionless: `mcp-method` differs from the body's method | 400 | `-32020` `Mcp-Method header does not match request method` |
| A notification the protocol does not define | 202 | empty (`isUndefinedNotification`, before the library sees it) |
| No `mcp-protocol-version` header, valid session | 200 | answered normally |

Some error objects carry an extra `_tag` key (`ParseError`, `InvalidRequest`, `MethodNotFound`) and some do not; the key file has each case.

### 1.3 Sign-in

`makeMcpAuthMiddleware` (`McpHttpServer.ts:330–472`), in this order:

1. **An `Origin` header is refused with 403 and an empty body**, before the credential is looked at (452). The endpoint is not for browsers.
2. **The bearer token is looked up in `McpSessionRegistry.resolve`** (396). That is the provider-process path. If it misses and a `McpClientAuthenticator` is installed, the token is tried as an outside client's (398): an OAuth client or a linked environment, whose session is a row in the auth tables (note 11).
3. **No caller: 401** with JSON `{"error":"invalid_mcp_credential","message":"A valid T3 Code MCP credential is required."}` and `cache-control: no-store`. The `www-authenticate` header depends on the token's shape (`looksLikeProviderToken`, 238: a registry token has no dot, a session token is `<payload>.<signature>`):

   | Sent | `www-authenticate` |
   |---|---|
   | nothing, or a scheme other than `Bearer` | `Bearer resource_metadata="<origin>/.well-known/oauth-protected-resource/mcp"` |
   | an unknown token without a dot | `Bearer error="invalid_token"` |
   | an unknown token with a dot | both, comma separated |

4. **Headers of an outside client** are applied: `T3-Mode-Limit` (`<runtimeMode>/<interactionMode>`; malformed gives 400 `{"error":"invalid_mode_limit",…}`), `T3-Sender-Thread`, `T3-Link-Label`. They are ignored for a thread caller. A linked caller while linked environments are off gets 403 `{"error":"linked_environments_off",…}`.
5. **The scope is completed** with the managed policy's `maxRuntimeMode`, three settings (`linkedEnvironmentsEnabled`, `agentFeedback.mode`, `workflowsEnabled`), the request's origin, `forge` (whether the thread's project has a pull request host: a cache of 1,000 entries for one minute, and at most one second of waiting, 375–436), and the `t3-tool-exposure` header.
6. The request runs with that scope as `McpInvocationContext`.

**The registry** (`McpSessionRegistry.ts`, whole file):

- State is one in-memory map from the SHA-256 of a token to `{scope, lastAlive, expired}`. Nothing is persisted.
- `issue({threadId, providerInstanceId, capabilities?, browserToolsAvailable?, subagent?})` draws a UUID as `providerSessionId` and 32 random bytes as the token (base64url), and returns the provider's configuration: `{environmentId, threadId, providerSessionId, providerInstanceId, endpoint, authorizationHeader: "Bearer <token>", browserToolsAvailable, capabilities}`.
- `endpoint` is `http://<host>:<port>/mcp` of the server's own listener, with `127.0.0.1` when it is bound to the unspecified address (113–115).
- The scope's `requestNamespace` is the `providerSessionId`. Every command id a tool derives starts from it (section 2.3), so a new credential is a new idempotency namespace.
- Capabilities are always `orchestration`, `worktree`, `pull-requests`, `issues`, plus what the caller of `issue` adds.
- **Liveness.** A token that was not used or touched for 24 hours stops resolving and is marked `expired`; only `touch(threadId)` revives it, a request cannot. Idle time is the larger of the wall-clock and the monotonic difference.
- `revokeProviderSession`, `revokeThread`, `revokeAll` delete records.

**Who issues and touches** (`ProviderSessionManager.ts`):

- `prepareMcpSession(threadId, providerInstanceId)` (751–876) runs when a session is opened for a thread (3728) and when a thread is attached to a live session (2184), under a per-thread lock.
- It reads the thread's agent access from settings (browser, device, the user's own MCP servers and disabled skills), asks the adapter whether it `supportsBackgroundWait`, and reads whether the thread is a subagent (`lineage.relationshipToParent === "subagent"`).
- If the thread already has a credential that still resolves and has the same thread, instance, `preview`, `device`, `background-wait` and subagent flag, it is kept and only the user's tools are refreshed. Otherwise the thread's credentials are revoked and a new one is issued.
- The result is stored with `McpProviderSessions.set({...config, tools, hasPendingWake, gatewaySignInRequired?})`: an in-memory map from thread id to configuration (`McpProviderSessions.ts` 285–322), which is what adapters read. `hasPendingWake` is an effect that says whether a delegated task of this thread will still wake it.
- `clearMcpSession` revokes on release and detach (877–898), unless the credential is reserved by an open in progress.
- `RunExecutionService` touches the thread's credential at the start of every provider turn (2289–2295) and every hour while the turn runs (2388).

**`configureMcp`** is an option of the session manager (394). With `false`, `prepareMcpSession` only clears the thread's entry and returns no credential (755–758), and the linked-environments flag is not read (642). So no adapter sees an MCP session: Claude gets no `t3-code` server, no pre-approved tools and no user MCP servers (section 1.4). Upstream's replay harness sets it to `false`, which is why the 158 recordings and the tapes never show an MCP configuration. The default is on.

### 1.4 How the configuration reaches the provider

**Claude** (`ClaudeAdapterV2.ts`). `openQuery` reads `mcpSessions.read(threadId)` when it opens a query (14830) and passes it to `claudeMcpQueryOverrides` (3081–3126):

- No session: nothing is added.
- With one: `mcpServers` is the user's servers plus

  ```json
  "t3-code": { "type": "http", "url": "<endpoint>", "headers": { "Authorization": "Bearer <token>" }, "timeout": 3900000 }
  ```

  The timeout is 65 minutes because `request_secret` can wait an hour (3075–3076).
- `allowedTools` gains `mcp__t3-code__*`, or in a read-only sandbox a fixed list of 19 read-only tools (3050–3070): `orchestrator_capabilities`, `list_scheduled_tasks`, `t3_background_wait`, `t3_thread_list`, `t3_thread_wait`, `t3_worktree_status`, `t3_worktree_list`, `t3_project_list`, `t3_project_read`, `t3_thread_search`, `t3_preview_list`, `t3_environment_read`, `t3_environment_links`, `t3_mcp_servers_read`, `t3_theme_read`, `html_preview`, `html_render`, `send_to_user`, `t3_submit_output`. The user's own servers are not pre-approved.
- Disabled skills become `skillOverrides: {<name>: "off"}` in the SDK settings.
- The tools therefore reach the model as `mcp__t3-code__<tool>`.
- The system prompt gains `T3_CODE_ORCHESTRATION_INSTRUCTIONS` (`packages/provider-core/src/server/orchestrationInstructions.ts:33`) only when the server is present (2931).
- The Stop hook reads `hasPendingWake` (14833–14841): while a goal is active and a delegated task will still wake the thread, it answers `{continue: false}`.
- The overrides are part of the key that decides whether a live query can be reused, so a new credential opens a new query.

talia's Claude client already registers MCP servers after `initialize` with `mcp_set_servers`, so the token is not on the command line (`crates/talia-claude`, note 20).

**Codex** (`CodexAdapterV2.ts` 1744–1875). `codexThreadRuntimeParams` puts the server into the thread's config as two entries, because one app-server serves many threads:

- `mcp_servers.t3-code`: `{url, tool_timeout_sec: 3900, http_headers: {Authorization}, disabled_tools: ["t3_thread_wait", "delegate_task"]}`
- `mcp_servers.t3-code-direct`: the same with the header `t3-direct-tools: 1`, `enabled_tools: ["t3_thread_wait", "delegate_task"]` and `omit_tools_from: ["code_mode", "deferred"]`. With that header `tools/list` answers only those two (recorded). The reason given: Code Mode runs a blocking wait as a nested call and the model keeps polling it.
- The user's servers go in as `mcp_servers.<name>` keys, and disabled skills as `skills.config`.

**ACP agents** reach `/mcp` through the stdio bridge (`AcpMcpStdioBridge.ts`, not read; note 14). A client that cannot defer tools itself sends `t3-tool-exposure: deferred` or `deferred-proxy` and is listed 4 or 5 tools (section 2.2).

### 1.5 A tool call on the wire

Recorded in `wire/session-2025-06-18.json`, `wire/tool-failures.json`, `wire/errors-2025-06-18.json`.

**Success.** `structuredContent` is the tool's result, and `content` repeats it as one text block of JSON:

```json
{"content":[{"type":"text","text":"{\"sentMessage\":\"Hello.\",\"message\":\"Shown to the user. Don't repeat it.\"}"}],
 "structuredContent":{"sentMessage":"Hello.","message":"Shown to the user. Don't repeat it."},"isError":false}
```

**A failure the tool declares** is a result, not a JSON-RPC error. Nearly all are `OrchestratorMcpFailure {code, message}`:

```json
{"_meta":{"website.effect/toolError":{"kind":"failure","tag":"OrchestratorMcpFailure"}},
 "content":[{"type":"text","text":"{\"_tag\":\"OrchestratorMcpFailure\",\"code\":\"task_not_found\",\"message\":\"…\"}"}],
 "isError":true}
```

The codes (`orchestratorMcp.ts`): `capability_denied`, `parent_not_active`, `provider_unavailable`, `model_unavailable`, `runtime_mode_escalation_denied`, `interaction_mode_escalation_denied`, `task_not_found`, `task_not_cancellable`, `thread_not_found`, `run_not_found`, `thread_not_sendable`, `thread_not_interruptible`, `invalid_request`, `orchestration_error`, `thread_credential_required`, `target_required`.

**A call the server refuses before the tool runs** is a JSON-RPC error with code `-32602`, status 200:

| Case | Message |
|---|---|
| Unknown tool, or a tool this caller is not listed | `Tool 'no_such_tool' not found` |
| An argument the advertised schema does not have | `Invalid parameters for tool 'send_to_user': Unknown argument "colour". Accepted arguments: message.` |
| A required argument missing | `Invalid parameters for tool 'send_to_user': Missing key\n  at ["message"]` |
| Wrong type | `Invalid parameters for tool 'send_to_user': Expected string\n  at ["message"]` |

An optional argument set to `null` is accepted. The texts after the colon are Effect Schema's and would have to be reproduced case by case; section 6 says how far that is worth doing.

### 1.6 Who a call runs as

The scope (`McpInvocationContext.ts` 157–181) is `{environmentId, capabilities, issuedAt, requestNamespace, thread | undefined, client | undefined, …}`. A provider process has `thread: {threadId, providerSessionId, providerInstanceId, subagent?}`; an outside client has `client: {sessionId, label, access, linked?, …}`.

**Listing rules.** A tool carries one `EnabledWhen` predicate (212–281), evaluated per request:

| Rule | Listed when |
|---|---|
| (none) | always |
| `hiddenFromOutsideClients` | the caller is a thread |
| `hiddenFromThreads` | the caller is an outside client |
| `hiddenFromSubagents` | the calling thread is not a subagent |
| `hiddenWithoutBackgroundWait` | the caller is a thread with the `background-wait` capability |
| `hiddenWithoutForge` | `forge` is not `false` |
| `hiddenWhileLinksOff` | linked environments are on |
| `hiddenWhileFeedbackOff` | agent feedback is not `off` |
| `linkedCallersOnly` | the caller is a linked environment |

The capabilities `preview` and `device` do not change the list (recorded: the same 91 with and without them); the tools check them when called.

**Access checks.** Every handler is built through one of the `McpToolAccess` constructors, which run before the tool's own code:

| Constructor | Check | Used by (of the traced tools) |
|---|---|---|
| `reads` | none | `orchestrator_capabilities`, `t3_thread_wait` |
| `readsHistory` | none; at most two run at once in the whole server (a semaphore) | `t3_thread_list`, `t3_thread_read` |
| `readsAsCaller` | the caller is a thread | `t3_background_wait` |
| `actsAsCaller` | the caller is a thread, and it is live | `delegate_task`, `task_status`, `task_cancel`, `send_to_user` |
| `writesThreads` | the caller is live; each named thread other than the caller's own runs within the caller's modes and belongs to the same link; the call runs under a `DispatchModeLimit` of the caller's modes | `t3_thread_send` |
| `startsThreads` | the caller is live; the started work's modes are resolved against the caller's; a linked caller is refused | `schedule_task` (new task) |
| `writes` | not a read-only client; the caller is live; not linked | `schedule_task` (update) |

"Live" (`isLiveCallerShell`, `threadAccess.ts` 220–231) reads the calling thread's shell row: not archived, its `providerInstanceId` is the caller's, and it has an active run or a pending background subagent of that provider. Otherwise the call fails with `parent_not_active`: `The calling provider no longer owns an active thread run.` A read-only outside client is refused by every writing constructor with `capability_denied`.

The comment on `t3_background_wait` explains why it has no live check: Claude can start a turn by itself before the server starts its run.

## 2. The tools

### 2.1 The catalogue

100 tools in 17 toolkits. `tools/list` answers them toolkit by toolkit, in this order (recorded, `listings.json`): preview (12), orchestrator (21), thread (8), workflow (1), attachment (3), project (8), feedback (1), environment (4), theme (2), previewControls (2), worktree (3), pullRequests (18), issues (8), device (4), message (1), html (2); the two of toolSearch appear only in the deferred modes of section 2.2. Every name, rule, argument list and description is in [23-mcp-tool-catalogue.md](23-mcp-tool-catalogue.md), grouped by what the tools touch:

| Group | Tools |
|---|---|
| Threads, runs and delegated tasks | 31 |
| Projects, worktrees and attachments | 14 |
| Pull requests and issues | 26 |
| Browser preview, devices and rendered HTML | 20 |
| Settings of the environment | 7 |
| The tool list itself | 2 |

**What each caller is listed** (recorded, `listings.json`):

| Caller | Tools | Difference from a Claude thread |
|---|---|---|
| A Claude thread | 91 | — |
| A Codex thread | 90 | no `t3_background_wait` |
| A subagent's thread | 89 | no `watch_pull_request`, `unwatch_pull_request` |
| A thread whose project has no pull request host | 82 | no `pull_request_*` (7), `ci_logs`, `ci_rerun` |
| An outside client | 62 | none of the 30 thread-only tools; has `t3_workflow` |
| `t3-tool-exposure: deferred` | 4 | `orchestrator_capabilities`, `delegate_task`, `task_status`, `tool_search` |
| `t3-tool-exposure: deferred-proxy` | 5 | the same and `tool_call` |
| `t3-direct-tools: 1` | 2 | `t3_thread_wait`, `delegate_task` |

No recorded caller is listed `t3_environment_links`, `t3_environment_link`, `t3_environment_unlink`, `t3_thread_handoff` (links off), `t3_thread_import` (linked callers only) or `t3_feedback` (feedback off).

**Advertised schemas.** `advertisedJsonSchema.ts` shortens what `tools/list` shows: it drops `additionalProperties: true`, safe-integer bounds, non-string enums and the `null` branch of optional properties, and merges tagged unions. Decoding uses the full schema, so a tool accepts more than it advertises, except unknown top-level arguments, which are refused (section 1.5). On `2025-06-18` a tool whose output schema is not an object is listed without `outputSchema` (10 tools); on `2026-07-28` it is listed with it. `catalogue.json` records both under `wireDifferences`.

### 2.2 Deferred listings

For clients that cannot defer tools themselves (`McpToolExposure.ts`). Recorded in `wire/deferred-tools.json`.

- **`deferred`**: the list starts with four tools. `tool_search {query}` scores every tool the caller may see (exact name 100, name contains 3, description 1), takes at most 10, and adds them to the session's loaded set. Its answer comes as **server-sent events**: first `notifications/tools/list_changed`, then the result `{"tools":[{name, description}…]}`. Later `tools/list` calls include the loaded tools. Loaded sets are kept in memory for at most 256 sessions.
- **`deferred-proxy`**: five tools, fixed. `tool_search` answers JSON with each tool's `inputSchema` (within 8,000 bytes) and `tool_call {name, arguments}` runs it. A refused argument comes back as an `isError` result whose text ends with `Expected inputSchema: {…}`.

### 2.3 Ids a tool derives

`stableCommandId` (896–912): `command:mcp:<enc(requestNamespace)>:<enc(operation)>:<enc(requestKey)>`, with `:<index>` appended for batch operations. `enc` is `encodeURIComponent`. `requestNamespace` is the provider session id of the credential (section 1.3). `requestKey` is the tool's `clientRequestId` argument, or a new UUID (1975–1976).

| Operation | Command | Tool |
|---|---|---|
| `delegate-task` | `delegated_task.request` | `delegate_task` |
| `delegate-task-wake-policy` | `delegated_task.wake-policy` | `delegate_task` in `wait` mode, when the wait ends without a result |
| `task-status-acknowledge` | `delegated_task.completion-delivery.acknowledge` | `task_status`, `delegate_task`; the key is always a new UUID |
| `thread-read-acknowledge` | the same | `t3_thread_read` of a child whose result is on the page |
| `thread-send` | `message.dispatch` | `t3_thread_send` |
| `cancel-task` | `thread.stop` | `task_cancel` |
| `cancel-task-queued-run:<runId>` | `queued-run.cancel` | `task_cancel`, once per queued run |
| `cancel-task-completion-delivery` | `delegated_task.completion-delivery.dispose` | `task_cancel` |
| `cancel-task-orphan` | `subagent.stop` | `task_cancel`, for a task whose child run is gone |
| `thread-stop`, `thread-interrupt` | `thread.stop`, the interrupt | `t3_thread_interrupt` |
| `create-thread`, `dispatch-thread`, `record-created-thread` (indexed) | `thread.create`, `message.dispatch`, `thread.created.record` | `create_threads` |
| `schedule-task` | none: it names the row (section 2.7) | `schedule_task` |
| `secret-pending`, `secret-cancelled` | `secret_request.record` | `request_secret` |
| `remote-delegate` | `delegated_task.remote.request` | `delegate_task` to a linked environment (note 22) |

Other derived ids: message `message:mcp:<ns>:<operation>:<key>` (`stableOperationMessageId`), thread `thread:mcp:<ns>:<key>:<index>`. From the command id of a delegation the orchestrator derives the task `node:delegated-task:<enc(commandId)>`, the child thread `thread:delegated-task:<enc(commandId)>` and the child's first message `message:delegated-task:<enc(commandId)>` (note 22, section 2.5). A thread link in a result is `[<title>](t3-thread://v2/<environmentId>/<threadId>)`.

Recorded receipts, in order, for one delegation, two follow-ups and three cancels: `…:delegate-task:delegate-1`, `…:task-status-acknowledge:<uuid>`, `…:thread-send:send-1`, `…:thread-send:send-2`, `…:cancel-task:cancel-1`, `…:cancel-task-queued-run%3A<enc(runId)>:cancel-1`, `…:cancel-task-completion-delivery:cancel-1`, the interrupt effect's `effect:command:mcp:<ns>:cancel-task:cancel-1:provider-turn.interrupt:<turn>:background-work-settled`, a second acknowledge, `…:cancel-task:cancel-2`, `…:cancel-task-completion-delivery:cancel-2`, `…:cancel-task:cancel-3`, `…:cancel-task-completion-delivery:cancel-3`, and two `command:effect:checkpoint.capture:<runId>` between them.

### 2.4 `delegate_task` (3081–3289)

Arguments: `task` (the prompt, at most 120,000 characters), `target? {providerInstanceId?, driverKind?, model?, options?, environmentId?, projectId?}`, `title?`, `role?` (`implementation | research | review | design | test | general`), `isolation?` (`shared | worktree`), `mode?` (`async | wait`), `timeoutMs?`, `clientRequestId?`, `runtimeMode?`, `interactionMode?`.

1. **A target in a linked environment** goes to `remoteDelegation.delegate` and is not followed here.
2. **The caller**: `loadThreadCaller` reads the calling thread with its active runs only. `target.projectId` other than the thread's project fails with `invalid_request`.
3. **The parent run** is the thread's latest active run, or for a background subagent whose run has settled, the thread's latest run (`backgroundSubagentRun`, 1670–1687). It must have a root node and belong to the caller's provider instance, else `parent_not_active`: `Delegated tasks require an active run owned by this MCP provider session.`
4. **The command id** is derived (operation `delegate-task`), and `threadManagement.hasReceipt(commandId)` says whether this is a repeat of an accepted call. A repeat skips the checks of steps 5 and 7 that could now refuse it, because the dispatch will replay.
5. **The target** (`resolveTarget`, 1818–1973). Default: the parent's instance and model. With `driverKind` only, the first healthy instance of that driver that is enabled for the project, the parent's own first. Failures: `provider_unavailable` (`Provider instance X is not registered.`, `No V2 provider adapter is registered for driver D.`, `No instance of driver D is enabled for this project.`, `Provider X cannot run a child task: …`), `model_unavailable`, `invalid_request` for a driver mismatch. Options are validated against the model's descriptors; inherited options are kept when instance and model are the parent's. An option that sets an agent's own mode is refused unless the caller has full access. On `provider_unavailable` or `model_unavailable` the instance is refreshed once and the resolution repeated.
6. **Modes** (`delegatedTaskModes.ts`): the child's runtime mode is the requested one or the parent's, never broader (`runtime_mode_escalation_denied`: `Child runtime mode X is broader than parent mode Y.`); an inherited mode the target does not offer steps down to the broadest it does. The same for the interaction mode.
7. **Isolation `worktree`** builds a workspace strategy. In a git project it resolves the parent checkout's `HEAD`, checks that the project root has that commit, and uses the parent's branch as `baseRef` when the branch still points there, else the commit, with `startFromOrigin: false`. `shared` (the default) sends no strategy: the child works in the parent's checkout.
8. **Dispatch**, inside an uninterruptible region, so that a caller that goes away cannot leave a child with a preparing run and nobody to prepare it:

   ```ts
   { type: "delegated_task.request", createdBy: "agent", creationSource: "mcp", commandId,
     parentThreadId, parentRunId, parentNodeId /* the run's root node */,
     task /* the prompt; for a role other than general, prefixed "Act as the <role> sub-agent for this task.\n\n" */,
     title?, modelSelection, runtimeMode, interactionMode, workspaceStrategy?,
     completionWake: mode === "wait" ? "settled_only" : "always" }
   ```

   It goes through `ThreadManagementService.dispatch`, which also checks that the target instance is enabled for the project unless a receipt exists. Note 22, section 2.5 describes the handler.
9. **The task id and child thread id** are read from the `subagent.updated` event with `origin: "app_owned"` in the dispatch result. If the child's `run.created` has `workspacePreparation`, `threadLaunch.prepareRun({commandId, threadId, runId})` is called.
10. **Return**: `readTask` (async) or `awaitTask` (wait), section 2.9.

Recorded (`tools/delegation.json`, steps 14 and 15): the command stored 13 events — `thread.created`; on the parent `node.updated`, `subagent.updated`, `turn-item.updated`; on the child `thread.metadata-updated`, `provider-thread.updated`, `run.created`, `run-attempt.created`, `node.updated`, `checkpoint-scope.created`, `message.updated`, `turn-item.updated`; and `context-transfer.created`. The result had `status: "starting"`, `workState: "working"` and `next`. The same call again returned the same result and stored nothing.

### 2.5 `t3_thread_read` (3825–3956)

Arguments: `threadId`, `view?` (`messages`, the default, or `activity`), `limit?` (default 10, at most 100), `runLimit?` (10, at most 50), `maxCharsPerItem?` (500, at most 20,000), `afterPosition?`, `beforePosition?`, `itemId?` with `textOffset?`, `environmentId?`. Numbers above a maximum are clamped, not refused.

- **Reads only**, except one case below. `loadReadableThread` (1689–1746) reads the thread's shell row; a missing or deleted thread fails with `thread_not_found`: `Thread X is no longer available.` followed by a hint (recorded). A delegated-task thread id given without its percent-encoding is retried encoded.
- It then reads the thread's recent and active runs (`latestRunLimit`), pending runtime requests, the provider turns of active attempts and the run count, and one page of the timeline with `threadManagement.getTimelinePage`. The page is newest first unless `afterPosition` is given.
- Messages are loaded by id per source thread, and each item's text is cut to `maxCharsPerItem`. The whole result is held under 30,000 bytes of JSON (`THREAD_READ_RESULT_MAX_BYTES`), because Claude Code saves larger MCP results to a file.
- **The one write.** When the caller is the thread's parent, the thread is its subagent, and the page shows a child task's terminal result, the tool calls `readTask` with the operation `thread-read-acknowledge`, which may send the acknowledge command of section 2.9. That is what "Reading a child's final result marks it delivered" in the description means.
- **Returns** `{thread, recentRuns, items, nextPosition, hasMore, earlierPosition, note?}`. `thread` has 36 fields (status, runs, modes, pull requests, settlement, lineage, counts); an item has `position`, `itemId`, `runId`, `messageId`, its type and text, `textTruncated` and `nextTextOffset`. The exact shape is in the key (steps 23 to 26 and 41).

### 2.6 `t3_thread_list` (3729–3824)

Arguments: `projectId?`, `allProjects?`, `statuses?`, `titleContains?`, `settled?`, `snoozed?`, `includeSubagents?`, `cursor?` (default 0), `limit?` (default 10), `environmentId?`.

- Reads only. The project is the argument, or the calling thread's; an outside client must name one (`target_required`).
- `threadManagement.listProjectThreads({projectId, includeSubagents})` gives the active threads' shell rows, without side chats, newest `updatedAt` first, then id descending. `includeSubagents` defaults to true.
- Filters are applied in memory: `statuses` (an empty list matches nothing), `titleContains` (NFC, lower case), `settled`, `snoozed`. For the page only, `getShellSnapshot` loads the full shell rows.
- **Returns** `{projectId, currentThreadId, threads, nextCursor, total}`; an item has 28 fields, among them `status`, `link`, `parentThreadId`, `relationshipToParent`, `pendingBackgroundTasks`, `settled`, `snoozed`, `pinned`.
- Recorded at four points of the scenario: before the delegation (1 thread), after it (2; 1 with `includeSubagents: false`; 1 for `statuses: ["running"]`), while the child ran, and at the end.

### 2.7 `schedule_task` (2595–2668) and what it leaves behind

Arguments: `prompt?`, `schedule?` (`{type: "interval", everyMs}`, `{type: "fixed_time", timeOfDay, weekdays?}`, `{type: "once", runAt}` or `{type: "webhook", …}`), `title?`, `enabled?`, `bindToCurrentThread?`, `freshSession?`, `clientRequestId?`, `scheduledTaskId?`, `projectId?`, `environmentId?`.

- **With `scheduledTaskId`** it is an update of the fields given (`updateScheduledTask`, 2691–2767). Without, `prompt` and `schedule` are required: `A new scheduled task needs \`prompt\` and \`schedule\`.`
- **No orchestration command is sent.** The tool calls `ScheduledTaskService.upsert`, which writes one row of the SQLite table `scheduled_tasks`.
- `bindToCurrentThread` defaults to true when the task is for the caller's own project. Bound: `thread_id` is the calling thread, `thread_mode: "continue"`, workspace `{"type":"root"}`. Unbound: `thread_mode: "new_thread"` and a worktree strategy from the project's default branch, `{"type":"worktree","baseRef":"origin/main","startFromOrigin":true}` in the recording (`resolveScheduledTaskBaseRef`: the remote's default branch, then `main` or `master`, then a local branch, then `"main"`). `freshSession` gives `thread_mode: "fresh_session"`.
- The row takes the caller's model selection and modes, `created_by: "agent"`, `creation_source: "mcp"`.
- **Id.** With a `clientRequestId` the row id is `scheduled-task:<command id of operation schedule-task>`, so a repeat rewrites the same row (recorded: same id, one row). Without, the service draws a UUID.
- **Returns** `{scheduledTaskId, title, prompt, enabled, projectId, boundThreadId, freshSession, schedule, nextRunAt, lastRunStatus}`, and `webhookUrl` once for a new webhook task. Pausing sets `enabled: 0` and `next_run_at: null` (recorded).
- **Access** (`handlers.ts` 92–141): a new task is `startsThreads` with no modes asked for and linked callers refused ("schedule tasks in this environment"); an update is `writes`, which needs the orchestration capability on top. `list_scheduled_tasks` is `reads`, `delete_scheduled_task` is `writes`. The handler checks `prompt` and `schedule` after the access check.
- **The schedule argument** (`orchestratorMcp.ts` 63–76) is `ScheduledTaskUpsertSchedule` or the same as JSON text, told apart by `type`. A value whose `type` names no member gets the union's text (`Expected { readonly "type": "interval", ... } | …`, with `| string | null` when it was not text); one that names a member gets that member's first failure. `everyMs` must be an integer above 0 and at least 60000; `timeOfDay` is trimmed and must match `^([01]?\d|2[0-3]):([0-5]\d)$`; `weekdays` are integers 0 to 6, and may be `null` in the object form but not inside the JSON text; `runAt` is trimmed and must pass `isIsoWithOffset`, whose `Date.parse` takes offsets up to 23:59 only. Checked against upstream's decoder under Node.
- **Errors** of the service: `Scheduled task <id> was not found.` (`task_not_found`), `Project <id> was not found.`, `bindToCurrentThread needs an agent running inside a T3 thread.`, `bindToCurrentThread binds to this thread, which belongs to a different project.`, `To move this task to a new thread with fresh sessions, first unbind it with bindToCurrentThread: false, then set freshSession: true in a second call.` (all `invalid_request`), and `Could not schedule task: …`, `Could not update scheduled task: …`, `Could not list scheduled tasks: …`, `Could not load scheduled task: …`, `Could not delete scheduled task: …` around the store's message (`orchestration_error`). A replayed `clientRequestId`, an update and a delete first check that the task's modes, and its bound thread's, are within the caller's (`requireScheduledTaskWithinLimits`). An update resets the workspace strategy only when the binding flips.
- **`list_scheduled_tasks {projectId?, scheduledTaskId?}`** lists the caller's project's tasks, or every task for a caller outside a thread, newest first. **`delete_scheduled_task {scheduledTaskId}`** returns `{scheduledTaskId, deleted: true}`. Recorded: steps 12 and 13.
- **Firing** is the scheduler's, later and without the tool: a bound task is sent with `threadManagement.sendToThread({mode: "queue", scheduledTaskId, …})` under the command id `scheduled-task:<taskId>:<startedAt ms>:<trigger>` and message id `scheduled-task-message:<the same>`; an unbound one through `threadLaunch.launch`. Not recorded.

### 2.8 `t3_background_wait`, `orchestrator_capabilities`, `send_to_user`

**`t3_background_wait {taskIds (1 to 20), waiting?}`** (`handlers.ts` 66–91; `ThreadManagementService.awaitBackgroundTasks`).

- No command and no event of its own. It finds the calling thread's active provider thread and its live session runtime and calls the adapter's `awaitBackgroundTasks({threadId, taskIds, awaited: waiting ?? true})`.
- Claude's implementation (`ClaudeAdapterV2.ts` 16773–16807) matches the ids against the background tasks it knows for the native thread, adds or removes them in an in-memory set of awaited tasks, and emits a roster update. That update is what keeps the thread shown as working; it reaches the event log the way every background-task change does (note 08).
- **Returns** `{matched, unmatched}`. Failures: no live session, `orchestration_error` `This thread has no live provider session.`; a provider without the member, `invalid_request` `This provider cannot mark background work as awaited.` (recorded on Codex); nothing matched while `waiting`, `task_not_found` with the long text in `wire/tool-failures.json`; no answer within 15 seconds, `orchestration_error`.
- Listed only with the `background-wait` capability, which the session manager adds when the adapter's capabilities say `supportsBackgroundWait` (Claude, Antigravity, Cursor, OpenCode).

**`orchestrator_capabilities {search?}`** (2974–3080). Reads only: the calling thread, the provider registry's snapshots, the adapter registry, settings. It rescans the thread's workspace for providers that have no snapshot of it yet. Returns `{parentThreadId, inheritedProviderInstanceId, inheritedModel, inheritedOptions, runtimeMode, interactionMode, providers: [{providerInstanceId, driverKind, displayName, models: [{id, label?, options?, favorite?}], omittedModels?, runtimeModes?, canRunChildTask, canRunCrossProviderChildTask, constraints}], features: {appOwnedSubagents: true, asyncPolling: true, cancellation: true, batchThreadCreation: true, threadManagement: true, incrementalThreadRead: true, scheduledTasks: true, maxBatchThreads: 20}}`. The model list is a short one (favorites, custom and inherited models first); `search` widens it.

**`send_to_user {message}`** (`toolkits/message/handlers.ts`, 15 lines). The handler returns `{sentMessage: <message>, message: "Shown to the user. Don't repeat it."}` and does nothing else: no command, no event, no state.

- The message is at most 4,000 characters (`SEND_TO_USER_MAX_LENGTH`, `packages/shared/src/toolOutput.ts`).
- It reaches the user because the provider reports the tool call as a `dynamic_tool` turn item whose output holds the result. The client turns a completed item with `sentMessage` in its output into a message entry (`packages/client-runtime/src/work-log/threadFeed.ts:3399–3412`).
- The projection marks such items for inline display: `ProjectionStore.ts:2566–2584` sets `inline_work_output` when the output matches `sentMessage` (and for tool names like `send_to_user` and `delegate_task`). talia's fold has this rule (`crates/talia-projection/src/fold/text.rs`).
- It is an `actsAsCaller` tool, so it fails with `parent_not_active` when the thread has no active run.

### 2.9 `task_status`, `task_cancel`, `t3_thread_send`, and the way back to the parent

**`readTask`** (2015–2251) is the result of `delegate_task` and of `task_status {taskId}`.

- It reads the task from the caller's `subagents` by id; it must be `app_owned` and the caller's own. Otherwise `task_not_found`, with the owner named if another thread has it, or the caller's open tasks listed (at most 10; recorded).
- From the child thread it reads runs, user messages, context transfers, subagents, provider threads, provider turns, runtime requests and nodes, and derives:
  - `status`: `queued`, `starting`, `running`, or the terminal status;
  - `workState`: `working`, `waiting_for_children` (the turn ended but work under the child is still open) or `result_available`;
  - `summary`: the stored result, or the text of the result run;
  - `latestTerminal*`: the newest finished run when it is not the task's own;
  - `hasPendingQuestion`, `pendingApproval`, `hasPendingChildRuns`.
- While the wait is not over it adds `next`: `Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left.`
- **Acknowledge.** When the status is terminal and the task's `completionDelivery` is neither `acknowledged` nor `disposed`, it dispatches `delegated_task.completion-delivery.acknowledge {parentThreadId, taskId, observedByRunId}`, where `observedByRunId` is the caller's latest active run of its provider instance, or null. Recorded: the first `task_status` of a finished task stored `subagent.updated` and `run.updated`; the second stored nothing.

**`awaitTask`** (2257–2312), for `mode: "wait"`: waits at most `min(45 s, timeoutMs ?? 30 s)` on five event streams (`subagent.updated` of the parent; `run.updated`, `subagent.updated`, `provider-thread.updated`, `runtime-request.updated` of the child), reading the task again after each event. A question or an approval ends the wait. If it ends without a terminal result, also when the call is cancelled, it dispatches `delegated_task.wake-policy {completionWake: "always"}` so that the result still wakes the parent later. Not recorded.

**`t3_thread_send {threadId, message, mode?, freshContext?, outputSchema?, clientRequestId?}`** (3957–4011; `ThreadManagementService.sendToThread`).

- Checks: the target exists; for a thread other than the caller's own the caller is live and the target runs within the caller's modes. The limit's refusal is `runtime_mode_escalation_denied` (checked first) or `interaction_mode_escalation_denied`: `Thread "<id>" runs in <rt>/<im>, above this caller's <rt>/<im> limit. For linked calls, this limit is also capped by the link's approved access. This call does not create an approval request. Have the user act directly in the target thread through an authorized client.`
- Dispatches `message.dispatch` with command id operation `thread-send`, message id `message:mcp:<ns>:thread-send:<key>`, `senderThreadId` the caller, `createdBy: "agent"`, `creationSource: "mcp"`.
- The dispatch mode comes from `mode` (default `auto`) and the target's state (`ThreadManagementService.ts` 897–1035): `steer_active` or `restart_active` with the run's id when a steerable run exists and the mode allows it; `queue_after_active` for `queue`, or for `freshContext`/`outputSchema` when a steerable run exists; else `start_immediately`. `freshContext` and `outputSchema` turn `steer` and `restart` into `queue`. A steerable run is the newest `running` run whose active attempt has a `running` provider turn (`latestSteerableRun`). `queue` reads no runs. `auto` adds `deliveryIntent: "auto"`, `queue` adds `explicitQueue: true`.
- Refusals, through `threadManagementFailure` (280–306): an archived thread, and a worktree that cannot be restored, are `thread_not_sendable`; `steer` or `restart` with nothing to steer, unless the command id has a receipt, is `thread_not_sendable` with `… Send with mode: "auto" or "queue" to start a new turn there.` appended; a provider instance the project has turned off is `invalid_request` with the refusal's own text. Any other dispatch error is `orchestration_error` `Unable to send to thread <id>: <user-facing text or message>`.
- Before the dispatch, unless it steers or there is no target turn, the thread's worktree is restored. A message with no run, or with no user-message item while its run is not queued, is `orchestration_error` (`ThreadManagementDurableRunProjectionError`). `restart` on a provider that cannot interrupt and restart reports `delivery: "restarted"` when the command's own events hold a `run_interrupt_request` item for another run.
- **Returns** `{threadId, link, messageId, runId, taskId?, status, delivery}`; `delivery` is `started`, `queued`, `steered` or `restarted`, read from the stored user-message item.
- **A send from a parent to its own child makes a new task.** The core does this, not the tool: after a `message.dispatch` to an app-owned subagent child that starts a new attempt, `recordSubagentFollowup` (`Orchestrator.ts` 10919–11150) gives the run a `delegatedTaskId` (an open follow-up's, or a new task copied from the original with the send's text as its prompt), and the tool answers it as `taskId`. Sends the child makes to itself are left out. Recorded (steps 27 and 29): each send stored on the child `run.created`, `run-attempt.created`, `node.updated`, `checkpoint-scope.created`, `message.updated`, `run.updated`, and on the parent `node.updated`, `subagent.updated`, `turn-item.updated`; the result carried `taskId: node:delegated-task:<enc(thread-send command id)>`. Both sends answered `status: "queued"`, `delivery: "queued"`: the first because the child's first run still waited for its checkpoint capture, the second because of `mode: "queue"`. A repeat with the same key stored nothing.

**`t3_thread_interrupt {threadId, runId?, reason?, stop?, clientRequestId?}`** (4072–4180; `ThreadManagementService.interruptThread`). The same checks as `t3_thread_send`. The reason sent is `Stopped by an agent` or `Stopped by an agent: <reason>`.

- `stop: true` is the thread's Stop button: `thread.stop {stopDelegatedTasks: false, reason}` under operation `thread-stop`, then `stopDelegatedTasks` for the thread's app-owned tasks under the caller's mode limit. Any failure is `orchestration_error` `Unable to stop thread <id>.`, except a mode limit met while stopping, which is `…_escalation_denied` `Thread <id> now runs in <rt>/<im> mode, above this caller's.` The answer's run is the one the stop's own events show interrupted (a `run.updated` to `interrupted`, or a `run_interrupt_request` item with a provider turn), with `status: "interrupt_requested"`, else `runId: null`, `status: "no_active_run"`.
- Otherwise, under operation `thread-interrupt`: a `runId` not on the thread is `run_not_found` `Run <run> does not belong to thread <id>.`; a terminal run answers its own status; a queued run is cancelled with `queued-run.cancel`; with no active run the answer is `no_active_run`, or `thread_not_interruptible` `Run <run> is not currently interruptible.` when a run was named, as it is when the named run is not the active one. The active run gets `run.interrupt {reason}` and the answer `interrupt_requested`. Dispatch errors are `Unable to interrupt thread <id>: …`.
- Neither command is checked for a provider instance the project has turned off: `ThreadManagementService.dispatch` checks only `thread.metadata.update` with a continuation, `message.dispatch`, `delegated_task.request`, `prepared-run.release` and `prepared-run.retry` (784–835).

**`task_cancel {taskId, reason?, clientRequestId?}`** (3294–3513).

1. `readTask` without acknowledging. A remote task goes to `remoteDelegation.cancel`.
2. `assertStoppable` walks the child and every app-owned thread under it and refuses if one runs in modes above the parent's.
3. If the task's status is not terminal, is not waiting for children, and the child has neither an active run nor a queued run of this task: `subagent.stop` on the parent for an orphaned task (result `cancelled`), else `task_not_cancellable`: `Delegated task X has no interruptible child run.`
4. **Stop**: `threadManagement.cancelDelegatedTask` dispatches `thread.stop {threadId: child, stopDelegatedTasks: false, reason: "Stopped by an agent[: <reason>]"}` under operation `cancel-task`, marks the task cancelled and stops the child's own delegates. Then one `queued-run.cancel` per queued run of the task or of the parent's messages.
5. **Then dispose**: `delegated_task.completion-delivery.dispose`, unless already disposed, so the stopped child's result does not wake the parent.
6. **Returns** `{taskId, status}`: `cancel_requested` for a task that was running; for one already terminal its status, or `cancelled` when the orphan stop cancelled it. A terminal task's child is stopped anyway, because it can still run work for a later turn.

Recorded (step 35, a running follow-up with a second one queued behind it): under `cancel-task`, `turn-item.updated`, `run.updated`, `subagent.updated`; under `cancel-task-queued-run…`, `run.updated`, `run-attempt.updated`, `node.updated`; three events without a command id, `subagent.updated`, `node.updated`, `turn-item.updated`, which are the system's own writes for the queued task that ended; under `cancel-task-completion-delivery`, `subagent.updated`. Result `cancel_requested`. Cancelling the queued follow-up afterwards answered `cancelled`, and cancelling the first, long finished task answered `completed`; each stored one `subagent.updated` from its dispose.

**The way back to the parent** is not part of the MCP server; note 22, sections 2.8, 2.9 and 2.11 describe it. In short: when the child's run ends the orchestrator writes the result on the parent (`subagent.updated`, `run.updated`, `node.updated`, `turn-item.updated`, `context-transfer.created` of kind `subagent_result`; recorded here in step 16), offers a delivery to the notification mailbox, and `ProviderContinuationService` sends it as a `message.dispatch` that is steered into the parent's running turn or queued for a new one. The effect worker confirms with `notification.delivery.accept`. The MCP tools take part in three places: `completionWake` on the request, the acknowledge that `task_status` and `t3_thread_read` send, and the dispose that `task_cancel` sends. The MCP scenario does not run the continuation service, so its parent gets the result records and no message.

## 3. State outside the event log

| State | Where | After a restart |
|---|---|---|
| Credentials: token hash → scope, last use, expired flag | `McpSessionRegistry`, memory | Gone. Every old token gets 401 `invalid_token`. A thread gets a new one, with a new `requestNamespace`, when its session is next opened or attached. |
| Per-thread MCP configuration, and with it kept HTML renders, kept tool results (for ACP), pending approval requests | `McpProviderSessions`, memory | Gone. |
| Credential reservations, the per-thread prepare lock, which credential each attached thread has | `ProviderSessionManager`, memory | Gone with the sessions. |
| Protocol sessions (`Mcp-Session-Id`), at most 10,000 | Effect's MCP runtime, memory | Gone. A client gets 404 `Unknown or expired MCP-Session-Id; …` and must `initialize` again. |
| Tools loaded by `tool_search`, per session, at most 256 sessions | `McpToolExposure`, memory | Gone; the list is short again. |
| Whether a thread's project has a pull request host | a cache in the auth middleware, 1,000 entries, one minute | Rebuilt. |
| Two permits for `t3_thread_list` and `t3_thread_read` | a process-wide semaphore in `McpToolAccess` | — |
| Open waits: `delegate_task` in `wait` mode and `t3_thread_wait` (each at most 45 s), `request_secret` (polls every 500 ms, up to 60 min) | the HTTP request's fiber and its event subscriptions | Cut. See section 8 for the wake policy. |
| Which background tasks a Claude thread awaits | the Claude adapter, memory | Gone with the provider process. |
| Scheduled tasks and their webhook deliveries | SQLite: `scheduled_tasks`, `scheduled_task_webhook_deliveries`, `…_pending`, `…_relay_deliveries` | Kept. Rows left `running` are marked failed with `Run was interrupted by a server restart.`, and the scheduler resumes. |
| Command receipts | the receipts table of the event store | Kept. They are what makes a repeated `clientRequestId` a replay, but only within one credential, because the id starts with the provider session id. |
| Milestones for outside clients | `MilestoneHub`, memory (note 14) | Gone. |

Timers the MCP side owns: none of its own. The 24-hour liveness window is checked when a token is used. The hourly touch belongs to a running turn. Scheduled tasks run on the server's shared scheduler under the name `scheduled-tasks`.

## 4. What the tools ask of the rest of the server

Everything the orchestrator toolkit does to threads goes through `ThreadManagementService`. The members the traced tools call:

| Member | Used by |
|---|---|
| `getThreadShell(threadId)` | every access check, every tool |
| `getThreadRecords(threadId, fields, filter)`, `getProjectThreadRecords`, `getRunCount` | caller loads (active runs only), `readTask`, `t3_thread_read` |
| `listProjectThreads`, `listActiveShellIndex`, `getShellSnapshot` | `t3_thread_list` |
| `getTimelinePage` | `t3_thread_read` |
| `getThreadEventSequence`, `streamStoredEventsFrom({threadId, afterSequence, eventType})` | the waits |
| `hasReceipt(commandId)` | `delegate_task` |
| `dispatch(command)` | every writing tool; it adds the provider-instance check |
| `sendToThread` | `t3_thread_send`, scheduled tasks |
| `cancelDelegatedTask`, `stopDelegatedTasks`, `listAppOwnedChildThreadIds`, `findAppOwnedTaskThreadId`, `delegatedTaskResultPending` | `task_cancel`, `readTask` |
| `awaitBackgroundTasks` | `t3_background_wait` |
| `isProviderInstanceEnabledForProject`, `assertProviderInstanceEnabled` | target resolution |

Beside it: `ProviderRegistry` (provider snapshots and models), `ProviderAdapterRegistryV2` (which instances have an adapter), `ServerSettingsService`, `ProjectService`, `ThreadLaunchService` (`isNonGitProject`, `childWorktreeRepositories`, `prepareRun`), `GitVcsDriver.resolveCommit`, `ScheduledTaskService`, `SecretRequests`, `RemoteDelegation`.

## 5. What talia has, and what each tool waits for

State of `rust-server` at `2594d0f`.

| Needed | For | In talia |
|---|---|---|
| An HTTP route beside `/ws` | everything | `talia-server` serves HTTP with axum; no `/mcp`. |
| JSON-RPC, the two protocol versions, sessions | everything | Not built. |
| The credential registry and the per-thread configuration | sign-in | Not built. The Claude adapter has the seam: `McpSessions::read(thread_id)` with `NoMcpSessions`, and `OwnMcpTools` (`crates/talia-claude/src/adapter/mod.rs`). `talia-claude` already sends `mcp_set_servers`. |
| Issuing at session open and attach; the touch at turn start | sign-in | Built since: `talia_core::ports::McpCredentials` (design `mcp.md`, milestone B). The hourly touch is not. |
| Shell row of a thread, shell snapshot, thread records | access checks, `t3_thread_list`, `readTask` | Built: `talia_projection::read::{thread_shell, shell_snapshot, thread_records}`. The record filters the tools pass (`runStatuses`, `subagentIds`, `latestRunLimit`, `messageRoles`, …) were not compared with what `thread_records` takes. |
| A page of the timeline | `t3_thread_read` | Not built (core.md section 19 leaves windowed reads out). |
| A subscription to stored events by thread and type | the waits | Built: `core.sink().subscribe(EventFilter…)` (core.md 21.6); a filter by event type was not checked. |
| A receipt lookup by command id | `delegate_task` | Built in the core (`receipts.rs`); not exposed as a read. `talia-mcp`'s `StorePorts::has_receipt` reads `orchestration_command_receipts` itself. |
| `message.dispatch` from an agent over MCP | `t3_thread_send` | Refused: `message.dispatch sent by an agent over MCP` (`dispatch/message/mod.rs`). Accepted since (core milestone D); `talia-server`'s `CoreCommands` sends MCP commands through `Core::dispatch`. |
| Queueing behind an active run; steering | `t3_thread_send` to a busy thread; result delivery | Refused as not built (`message/queue.rs`, `message/steer.rs`). Built since (core M4 and M5). |
| `recordSubagentFollowup`: a send to a subagent child bound to a follow-up task | `t3_thread_send`'s `taskId`, `task_status` and `task_cancel` of a follow-up | Not built (design `mcp.md`, milestone F). |
| `delegated_task.request`, app-owned subagents | `delegate_task` | Not built; left out by D16. Built since (core milestone D, design `mcp.md` milestone E for the tool). |
| `…completion-delivery.acknowledge` and `.dispose`, `delegated_task.wake-policy` | `task_status`, `task_cancel`, `wait` mode | Not built. The acknowledge is built since (core milestone D); `task_status` sends it. |
| `thread.stop` | `task_cancel` | Built, but refused on a run with delegated tasks or an app-owned subagent (core.md 21.2, item 13). |
| `queued-run.cancel`, `subagent.stop` | `task_cancel` | Not built. |
| The continuation worker, the notification mailbox, `notification.delivery.accept` | the result reaching the parent | Not built. Built since (core milestone D). |
| `ThreadLaunchService.prepareRun`, worktree creation | `isolation: "worktree"` | Not built. |
| Provider snapshots with models | `orchestrator_capabilities`, target resolution | Built in part: `talia-server` answers `orchestrator_capabilities` with the list `subscribeServerConfig` gives the client (`config::providers`), its settings' hidden models, model order, favorites and project overrides, and an instance counts as orchestration-capable when it has an adapter (only `claudeAgent` instances do). A Claude instance carries the models of its CLI's version; every other instance is reported `ready` with no models. The workspace rescan (`scanWorkspace`, `withWorkspaceModels`) is not built: every caller sees the instance's own models. |
| The `scheduled_tasks` table, the scheduler | `schedule_task` | Not built. The table exists in a copied database (migration 133). The table and the three tools are built since (`talia-schedule`, mcp.md milestone G); the scheduler is not. |
| The adapter member `awaitBackgroundTasks` | `t3_background_wait` | Built in the Claude adapter (`crates/talia-claude/src/adapter/session/runtime.rs`). Nothing calls it: the core has no `ThreadManagementService.awaitBackgroundTasks`. |
| `inline_work_output` for `send_to_user` items | `send_to_user` | Built in the fold. |

So the tools sort into three sets:

1. **Need only the transport, sign-in and reads that exist**: `send_to_user`, `t3_thread_list`, `orchestrator_capabilities` (once provider snapshots carry models), `t3_background_wait` (once the core passes the call to the adapter).
2. **Need one new read or one new store**: `t3_thread_read` (the timeline page), `schedule_task` (the table; firing can come later).
3. **Need the delegation part of the core**: `delegate_task`, `task_status`, `task_cancel`, `t3_thread_send`.

## 6. Checking a Rust port

In order of how much each proves for its cost:

1. **Replay the wire files.** A test starts talia's `/mcp` with a registry that knows the recorder's six callers, sends every `request` of `verifier/expected-mcp/wire/*.json` in order and compares status, the listed headers and the body as JSON. This covers the protocol, sign-in, error texts and the two tools that need no orchestrator.
2. **Compare the catalogue.** `tools/list` for each caller of `listings.json` by name and order, and every definition with `catalogue.json` as a JSON value. The descriptions and schemas are what the model reads, so they must be upstream's exactly. The cheapest way to get them right is to ship `catalogue.json`'s definitions as data and not write them again in Rust.
3. **Drive talia with upstream's client.** Effect's `McpClient` (`effect/ai/McpClient.ts`) run under Node against talia's endpoint, as `talia-server`'s tests already do with upstream's WebSocket client. It proves that a real client can initialize, list and call.
4. **Replay the tool scenario.** The 44 steps of `tools/delegation.json` against talia's core on the tape of the same recording, comparing each result, each step's event types and command ids, and the final projections, receipts and `scheduled_tasks` rows, without the paths in `volatile-mcp.json`. The tape is `verifier/tapes-mcp/codex/delegation.json`, recorded by hooking `verifier/upstream-tape/` into the scenario's test (`verifier/expected-mcp/README.md`); `talia-server/tests/mcp_delegation.rs` plays it for steps 14 to 19.
5. **The real `claude` CLI against talia's endpoint**, behind an opt-in flag as `TALIA_CLAUDE_REAL` is: one turn that calls `send_to_user`. This is the only check that shows which protocol version and headers Claude Code really sends (section 8).

Argument-error texts (section 1.5) come from Effect Schema. Matching `Unknown argument "x". Accepted arguments: a, b.` and `Missing key\n  at ["k"]` for top-level keys is cheap and covers what a model usually gets wrong. Matching every nested schema message is not worth building before something depends on it; the model reads these texts, no program parses them.

## 7. What earlier notes had wrong or missing

- **[Note 14](14-boot-mcp-feature-triage-memory.md) called the endpoint stateless.** Only the 2026-07-28 protocol is. On 2025-06-18 the server issues `Mcp-Session-Id`, requires it afterwards, and ends it on `DELETE`.
- **Note 14 said the credential is touched hourly during runs.** It is also touched at the start of every provider turn, which is what keeps a thread that is used once a day signed in.
- **Note 14's tool inventory** was names read from the toolkit files with descriptions inferred. The names were right, all 100 of them. The catalogue is now recorded from the running server, with each tool's description, arguments and listing rule.
- **Note 14 marks `mcp` DEFER.** That holds for a first message only: agents send a large share of all commands through MCP.
- **[Note 22](22-daily-use-commands.md), section 2.11** said `task_cancel` sends the dispose before it stops the child. It stops first and disposes afterwards (3474–3512; recorded order of receipts).
- **Note 22, section 3** had no rows for the ids the MCP tools derive. Section 2.3 above has them, and note 22 now points here.
- **Note 22, section 4.2** listed `task_cancel` as one unit as not confirmed. It is now recorded (`tools/delegation.json`, steps 35 to 40).

## 8. Not confirmed

- **Which protocol version Codex uses against `/mcp`**, and which headers it sends. A real trace shows several `POST /mcp` per `tools/call`, which fits a client that initializes and lists often, but says no more.
- **Claude Code, seen since against talia's `/mcp`** (`crates/talia-server/tests/mcp_real.rs`, Claude Code 2.1.337 through the Agent SDK, one turn): it uses only the sessionless `2026-07-28` protocol. It sent `server/discover`, `tools/list`, `subscriptions/listen`, `tools/call` and `subscriptions/listen` again; no `initialize`, no `Mcp-Session-Id`. Every request had `accept: application/json, text/event-stream`, `content-type: application/json`, `authorization`, `mcp-method`, `mcp-protocol-version: 2026-07-28` and `user-agent: claude-code/2.1.337 (t3-code, agent-sdk/0.3.321)`; `tools/call` also had `mcp-name`. 
- **`subscriptions/listen`, settled.** Upstream mounts Effect's `McpServer.layerHttp` (`McpHttpServer.ts` 1657–1665) without `allowSubscriptions`, so subscriptions are on: that is why discovery advertises `tools: {listChanged: true}` (with `allowSubscriptions: false` it would advertise `false` and answer "Method not found", `McpServer.ts` 2917–2920; `layerHttpRequestScoped`, which upstream does not use, always does). Effect's `v2026_07_28.ts` 474–585 then acknowledges and holds the request open until the client ends it; `McpServer.ts` 3183–3190 writes it as server-sent events and 3295–3318 adds a `: keepalive` comment every 15 seconds. Recorded from upstream's transport in `verifier/expected-mcp/wire/subscriptions-2026-07-28.json`: status 200, `content-type: text/event-stream`, one event `notifications/subscriptions/acknowledged` with `_meta["io.modelcontextprotocol/subscriptionId"]` = the request id and `notifications` holding only `toolsListChanged: true` when asked (the server has no prompts or resources, so nothing else is honoured), and the stream still open after 2 s. A filter that does not decode (no `notifications`, a flag that is not a boolean) gets one event, the error `{"code": -32602, "message": "Invalid method parameters"}`, and the stream ends. The listen result is written only after the client ended, so no client sees it. talia does the same (`protocol.rs`, `Call::listen`), sends no change notifications on the stream (its tool list does not change while it runs; whether upstream's ever does was not checked), and ends open streams when the server shuts down. With that answer, the same Claude Code in one try-path turn sent `server/discover`, `tools/list`, one `subscriptions/listen`, `tools/list` again right after the acknowledgement, then its tool calls; with "Method not found" it had retried the listen instead.
- **What `McpSessionRegistry.issue` produces at run time** was read, not recorded: the recorder admits callers through a stand-in `resolve`.
- **`t3_background_wait` succeeding on Claude.** Recorded only against a stand-in for `awaitBackgroundTasks` (the wire file) and as a refusal on Codex (the scenario). Which events the roster update stores was not followed here.
- **`delegate_task` in `wait` mode**, with `isolation: "worktree"`, to another provider, and every refusal of target resolution: read, not recorded.
- **Whether a wait that is cut by a crash still upgrades the wake policy.** The upgrade runs in a finalizer; a killed process runs none. Inferred: a `wait` delegation whose server dies keeps `completionWake: "settled_only"`.
- **A scheduled task firing**, and its command ids as stated in section 2.7: read from `ScheduledTaskService.ts`, not run.
- **Paging of `tools/list`.** None was seen with 91 tools; whether the library pages at some size was not read.
- **The `accept` header.** The recorder always sent `application/json, text/event-stream`; what the server does without it was not tried.
- **`create_threads`**, read and exercised (`OrchestratorMcpService.ts` 3514–3726): creates siblings sequentially, dispatches the prompt separately on retry if the create receipt has no `run.created`, then records each thread on the caller's run via `thread.created.record`. Earlier commits survive a later refusal.
- **Linked callers and remote delegation** (`peer/`), `request_secret`, and most toolkits outside orchestration and messages: schemas and descriptions recorded, handlers not read.
- **Elicitation** (`McpClientInput.ts` 99–170): session clients answer `elicitation/create` over the original tool call's event stream by posting a JSON-RPC response with the same session id. `tool_call` keeps that client; its sessionless proxy does not inherit the retry input. Exercised with the PR toolkit. `events/stream` and webhooks were read in outline, not exercised.
- **The record filters** the tools pass to `getThreadRecords` were not compared with talia's `thread_records`.
