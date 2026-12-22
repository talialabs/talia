> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 13/22 (59%) of cited lines unchanged, 12% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Codex and ACP adapters, and the provider framework

- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts` (about 3,500 of 10,360 lines; ranges below), `packages/effect-codex-app-server` (hand-written sources in full, generator and replay in part), `packages/effect-acp` (client.ts 580–1140, protocol.ts 190–240, meta.gen.ts), `packages/provider-acp/src/server/adapter.ts` (459–878, 1003–1382, outline), `packages/provider-acp/src/server/AcpSessionRuntime.ts` (1900–1920, 2380–2420, outline), `packages/provider-acp/src/server/clientPolicy.ts` (1–140, 220–369), `packages/provider-acp-registry` (adapter.ts mostly, AcpRegistrySupport.ts 1210–1300), `packages/provider-core/src/server` (12 files in full), `apps/server/src/provider` (selected files), the Codex and ACP replay fixtures, and secondary providers by package.json and grep only.
- Pass: first pass (most of the ACP adapter body was not read). `CodexAdapterV2.ts` has since been read in full by note 18, which also corrected this note where marked *(corrected by note 18)*. The ACP adapter has since been read in full by note 21, which corrected this note where marked *(corrected by note 21)*.

This note was written for whoever ports this area to Rust. The Rust server must stay wire-compatible with the existing TS clients and will be checked by replaying upstream's recorded provider transcripts. A claim marked *(inferred)* was not verified by reading the code. Everything else was read in source. `ClaudeAdapterV2.ts` is out of scope.

## Summary

- **Adapter interface.** It is one Effect service, `ProviderAdapterV2`, in `packages/provider-core/src/server/ProviderAdapter.ts`. Each adapter opens a `SessionRuntime` that emits a closed union of about 17 event types and exposes about 35 methods, roughly half of them optional. Orchestration also relies on rules written in `docs/internals/03_providers.md`, not in the types: settle everything on a terminal event, take startup phases only from real protocol signals, keep health checks passive.
- **Codex.** Codex is a JSON-RPC client for `codex app-server` over stdio NDJSON. The frames carry no `jsonrpc` field. Schemas are generated from the Rust crate `codex-rs/app-server-protocol` at ref `687a119f0fcaace47e1f1abcc77cec6c813fd6da`, so a Rust port can use that crate's types instead of the 56k-line `schema.gen.ts`. `CodexAdapterV2.ts` is 10,360 lines, and almost all of it is one `openSession` closure (lines 2299–10358).
- **ACP.** A generic adapter (`packages/provider-acp/src/server/adapter.ts`, 13,352 lines) is customised through about 80 flavor hooks. It runs on `effect-acp`, which negotiates ACP v1 and v2 in a single `initialize`. The registry provider installs agents from the public ACP registry (binary, npx or uvx). "Strict compliance" means two things: a docs policy (no agent-id branches in the generic adapter) and a strict NDJSON parser. The registry adapter still branches on about 11 agent ids.
- **Provider instances.** Drivers produce instances. Each instance holds a snapshot, an orchestration adapter, text generation, and optional auth and maintenance. A bundled `model-manifest.json`, refreshed from GitHub main, controls model lists and version compatibility.
- **Fixtures.** Codex fixtures are raw, strictly linear wire transcripts with literal ids and a few normalizations. ACP fixtures are logical frames with `<any>` wildcards, replayed by a fake agent subprocess. Expected outputs are semantic TS assertions, not golden event dumps, so the Rust verifier needs its own oracle.

## Reading coverage

### Read fully

- provider-core, in `packages/provider-core/src/server/`:
  - `ProviderAdapter.ts` (943 lines), `ProviderHost.ts`, `driver.ts`, `adapterDriver.ts`
  - `instanceEnvironment.ts`, `instanceIdentity.ts`, `selectionTransition.ts`, `mcpSession.ts`
  - `compatibility.ts`, `snapshot.ts`, `auth.ts`, `maintenance.ts`
- `packages/effect-codex-app-server/`: `src/client.ts`, `src/protocol.ts`, `src/_internal/stdio.ts`, `src/_internal/shared.ts`, `src/rpc.ts`, `src/schema.ts`, `package.json`.
- `apps/server/src/provider/CodexThreadRevert.ts`, `apps/server/src/provider/builtInDrivers.ts`, `apps/server/src/codexModelOptions.ts` (14 lines).
- `packages/effect-acp/src/_generated/meta.gen.ts`.

### Read partially

- `apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts`. I read lines 186–555, 740–1140, 1346–1480, 1714–2532, 5540–6380, 6600–7220, 8195–8800, 8893–9362 and 10019–10360, plus an outline and comment greps. [Note 18](18-codex-adapter.md) reads all 10,360 lines.
- Codex generator, replay and provider:
  - `packages/effect-codex-app-server/scripts/generate.ts`: lines 1–520 plus a grep.
  - `packages/effect-codex-app-server/src/replay.ts`: about lines 1–330 and 420–545.
  - `packages/effect-codex-app-server/src/_generated/meta.gen.ts`: method lists only.
  - `apps/server/src/provider/CodexProvider.ts`: lines 600–880.
  - `apps/server/src/provider/codexLaunchArgs.ts`: head only.
- `packages/effect-acp/`:
  - `src/client.ts`: 580–1140 plus a grep.
  - `src/protocol.ts`: 190–240 plus snippets.
  - `src/compat.ts`: head only.
  - `scripts/generate.ts`: snippets.
- `packages/provider-acp/src/server/`:
  - `adapter.ts`: 459–878 and 1003–1382, plus an outline of all 13,352 lines.
  - `AcpSessionRuntime.ts` (3,285 lines): outline, 1900–1920 and 2380–2420.
  - `clientPolicy.ts`: 1–140 and 220–369.
  - `mcpOverAcpBridge.ts`: head only.
- `packages/provider-acp-registry/`: `src/server/adapter.ts` (most of it); `src/server/AcpRegistrySupport.ts` (grep plus 1210–1300).
- Provider framework:
  - `apps/server/src/provider/ProviderInstanceRegistry.ts`: 1–140.
  - `apps/server/src/provider/ModelManifest.ts`: grep.
  - `apps/server/src/provider/model-manifest.json`: sampled.
  - `packages/provider-core/src/server/IdAllocator.ts`: 1–345.
  - `packages/provider-core/src/server/maintenanceResolver.ts` (1,648 lines): grep.
- Fixtures:
  - `apps/server/src/orchestration-v2/testkit/fixtures/simple/codex_transcript.ndjson`
  - `.../simple/registry_transcript.ndjson`
  - `.../acp_elicitation/registry_transcript.ndjson`
  - `.../simple/codex_output.ts`
  - `.../simple/input.ts`
- Testkit: `apps/server/src/orchestration-v2/Adapters/AcpRegistryAdapterV2.testkit.ts` and `apps/server/scripts/acp-replay-agent.ts` (329 lines), both by grep.
- Secondary providers (`packages/provider-{cursor,opencode,pi,muse,kiro,fx}`): package.json files and transport greps only.
- `docs/internals/03_providers.md` and `packages/contracts/src/orchestrationV2.ts` (capabilities, about lines 347–493).

### Not read

- Generated schemas:
  - `packages/effect-codex-app-server/src/_generated/schema.gen.ts` (56,594 lines)
  - `packages/effect-acp/src/_generated/schema.gen.ts` (10,035 lines)
  - `packages/effect-acp/src/_generated/schema-v1.gen.ts` (10,591 lines)
- Provider framework:
  - `packages/provider-core/src/server/errors.ts`
  - `apps/server/src/provider/ProviderRegistry.ts` (1,615 lines)
  - the provider maintenance runner (851 lines)
  - `managedProvider.ts`, `snapshotProbe.ts`, `failure.ts`, `sessionConfig`
  - `ProviderAuthService`
  - `apps/server/src/orchestration-v2/testkit/ProviderReplayHarness.ts`
- Codex support: `apps/server/src/provider/Drivers/CodexDriver.ts` (517 lines), `CodexHomeLayout`, `CodexChatGptAuth`, `subagentProjection`.
- ACP support:
  - `packages/provider-acp/src/server/runtimeModel.ts` (1,876 lines)
  - `clientTerminals`, `elicitationForm`
  - `packages/provider-acp-registry/src/server/driver.ts` and `probe.ts`
- Secondary providers: all adapter bodies, and `apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts` beyond a grep.
- Test files (`*.test.ts`) were skipped by instruction.

## 1. Adapter interface and capabilities

### `ProviderAdapterV2` service

Defined in `packages/provider-core/src/server/ProviderAdapter.ts`, lines 909–943:

- `instanceId`, `driver`
- `checksVersionAtHandshake?`
- `retired?: Effect<void>`
- `getCapabilities()`
- `planSelectionTransition(input)` returns one of `apply_on_next_turn | restart_session | create_with_handoff | reject` (see `selectionTransition.ts`).
- `needsOwnTurn?({text, providerThreadId})` must not do I/O.
- `openSession(input): Effect<SessionRuntime, Error, Scope>`

### `ProviderAdapterV2SessionRuntime`

Lines 782–907. A `?` marks an optional member.

- **Identity**
  - `instanceId`, `driver`, `providerSessionId`, `providerSession`
  - `canResumeAfterRestart?`
- **Events**
  - `events: Stream`
  - `subscribeEvents?`
- **Background work**
  - `hasPendingBackgroundWork?`, `hasPendingBackgroundWorkForThread?`
  - `backgroundTasksEndWithProcess?: true`
- **Model and context**
  - `getModelContextWindow?`, `canReuseContextUsage?`
  - `nativeTurnKept?`
  - `normalizeThreadLoadModelSelection?`
- **Threads and turns**
  - `ensureThread`, `resumeThread`
  - `injectHistory?`, which returns a boolean
  - `startTurn`, `resumeTurn?`, `steerTurn`
  - `compactThread?`, `applyModelSelection?`, `applyThreadTitle?`
- **Stopping**
  - `stopTask?`, `awaitBackgroundTasks?`
  - `interruptTurn`, `stopSubagent?`
  - `unloadThread?({awaitClosed, archive})`
- **Requests and snapshots**
  - `respondToRuntimeRequest`, `readThreadSnapshot`
  - `uploadFeedback?`
- **MCP**
  - `mcpApps?`: `listTools`, `callTool`, `readResource`
  - `mcpSignIn?`: `start`, `complete`, `reconnect?`
- **History**
  - `rollbackThread`, whose target is `thread_start` or `provider_turn`
  - `forkThread`

### Event union `ProviderAdapterV2Event`

Lines 101–252.

- **Threads and sessions**
  - `app_thread.created`
  - `provider_session.updated`
  - `provider_thread.updated`: pendingBackgroundWork, sessionScoped, retainedNativeTurnIds
  - `thread_model_selection.updated`: `changes {id, from, to}`
- **Turns and items**
  - `provider_turn.updated`: retainedRuntimeRequestIds
  - `node.updated`, `subagent.updated`, `message.updated`
  - `turn_item.updated`: sessionScoped
- **Steering and background work**
  - `steer.updated`: pending, completed or cancelled; `atPromptStart`
  - `background_work.updated`: providerTurnId, pending
  - `background_work.lost`
- **Not persisted**
  - `command_output.delta`
  - `prompt_suggestion.updated`, which can arrive after the root turn has finished
- **Requests and plans:** `runtime_request.updated`, `plan.updated`.
- **`turn.terminal`** has two variants:
  - Not failed: completed, interrupted or cancelled, with `threadDisposition` (`reusable|broken`), `promptDropped` and `retainedRuntimeRequestIds`.
  - Failed: `failureItemOrdinal`, `failureItemId`, `failure`, `retry`, `retryStartedAt`, `childTurnsContinue`.

### Errors and inputs

- **Errors:** 20 tagged errors, including `ThreadInUse`, `SteerDeclined`, `InterruptTimeout`, and `Protocol` with reason `previous_turn_active | attachment_unreadable`. I did not read `errors.ts`; the list comes from `ProviderAdapter.ts`.
- **`OpenSessionInput`:** threadId, providerSessionId, modelSelection, runtimePolicy, promptSuggestions, resumeFromSession, initialNativeThreadId.
- **`TurnInput`:**
  - appThread, runId, runOrdinal, providerTurnOrdinal, restartContinuationOfRunId
  - resume, attemptId, rootNodeId, providerThread
  - message, inlineContextLength, modelSelection, runtimePolicy
  - `appContext[{key, text, updatedAt}]`, agentFeedback
- **`RuntimePolicy`:** runtimeMode, interactionMode, cwd, `approvalPolicy?`, `sandboxPolicy?`, `maxRuntimeMode?`, `workspace{folders, extraRoots}`.

### Capabilities

The schema is in `packages/contracts/src/orchestrationV2.ts`, about lines 347–493. Its groups are:

- sessions, threads, turns, streaming, tools, approvals
- planning, subagents, context, checkpointing
- identity, which records how strong native refs are
- `runtimePolicy.enforcement`: `native | client-boundary`, default client-boundary

### Orchestration rules from `docs/internals/03_providers.md`

- Every terminal path settles open tool calls, subagents and pending requests.
- `startupPhase` must come from real protocol signals. Events emitted during `openSession` are invisible.
- Early Stop is gated on the turn-started signal.
- Usage-limit errors are classified as `usage_limit` with a reset time.
- When rollback is unsupported, it is rejected before any file is touched.
- A permission mode the provider does not offer falls back to Supervised.
- Health checks stay passive.
- Every manifest edit bumps `updatedAt`.

### Host and driver

- **`ProviderHost`** (`ProviderHost.ts`) provides:
  - paths, and settings (`get`, `withSnapshot`, `changes`, `subscribe`)
  - `shouldRunBackgroundWork`, `awaitServerReady`, `resolveAttachmentPath`, `trackAgent`
  - `credentials(namespace, bindingId)`
  - a compatibility lookup
- **`ProviderDriver`** (`driver.ts`) has driverKind, metadata, configSchema, defaultConfig, `create(input)` returning a `ProviderInstance`, and `usage?`.
- **`ProviderInstance`** has:
  - instanceId, driverKind, enabled
  - continuationIdentity, which defaults to `${driver}:instance:${instanceId}`
  - snapshot (a `ManagedServerProvider`), `snapshotForCwd?`, `runtimeModeLimitsForCwd?`, `workspaceRescans?`
  - `refreshModels?`, `invalidateCaches?`, `afterUpdate?`, `consumeResetCredit?`
  - orchestrationAdapter, textGeneration
  - `auth?`, `acpSessionManagement?`

## 2. Codex

### Where the schemas come from

`packages/effect-codex-app-server/scripts/generate.ts` generates from openai/codex `codex-rs/app-server-protocol` at ref `687a119f0fcaace47e1f1abcc77cec6c813fd6da`.

- JSON Schema comes from `schema/json`, `schema/json/v1` and `schema/json/v2`.
- Method lists are regex-parsed from `schema/typescript/{ClientRequest,ClientNotification,ServerRequest,ServerNotification}.ts`.
- This is a Rust crate, so a Rust port can depend on its types at that ref.

The generator also patches the schema:

- Adds the `thread/settings/update` request and some hand-written schemas.
- Opens these enums so unknown values pass:
  - `PlanType`
  - `HookEventName`
  - `MessagePhase`, which also gains `partial_answer`
  - `CodexErrorInfo`
- For `imageGeneration` items, adds `fileId` and makes `result` optional.
- Accepts a `GcpAccount` type.
- Closes structs with `additionalProperties:false`.
- Normalizes nullable fields.

`src/client.ts` also patches `V2TurnStartParams` with `collaborationMode`, `additionalContext` and `cyberAccessProgram`.

### Transport

`src/protocol.ts`, `src/_internal/stdio.ts`:

- **Framing:** NDJSON with no `"jsonrpc":"2.0"` field. Request ids are integers starting at 1. A line may be at most 128 MiB.
- **Queues:** raw messages go through sliding queues of 32.
- **Server requests:**
  - At most 32 handlers run at once; past that the client replies "overloaded".
  - `serverRequest/resolved` interrupts the handler that is still pending.
  - A handler defect becomes an internalError reply.
- **Decode failures:** a notification that fails to decode is dropped, with one warning per (method, issue) pair.
- **Exit:**
  - On termination, all pending requests fail.
  - There is a 250 ms grace period to read the exit status.
  - The last 8 KiB of stderr is kept, with an excerpt heuristic.

### Protocol surface

| Direction | Methods |
|---|---|
| Client requests (typed) | `initialize`; `config/read` (`includeLayers:false`); `thread/start` (`threadSource` user or subagent), `thread/resume`, `thread/fork`, `thread/unsubscribe`, `thread/archive`, `thread/unarchive`, `thread/read`, `thread/turns/list`, `thread/revert`, `thread/name/set`, `thread/goal/get`, `thread/goal/set`, `thread/goal/clear`, `thread/compact/start`, `thread/inject_items`, `thread/settings/update` (serviceTier); `turn/start`, `turn/steer` (`clientUserMessageId`, `expectedTurnId`), `turn/interrupt`; `account/rateLimits/read`; `mcpServerStatus/list`, `mcpServer/tool/call`, `mcpServer/resource/read`, `mcpServer/oauth/login`; `config/mcpServer/reload`; `feedback/upload` |
| Probe (inferred) | `account/read`, `skills/list`, `model/list` |
| Client requests (raw, not in the schema, via `raw.request`) | `thread/sample`, `thread/backgroundTerminals/terminate {threadId, processId}`, `thread/backgroundTerminals/list {threadId, cursor?}` returning `{data: [{processId}], nextCursor}` *(corrected by note 18)*, `thread/unarchive`, raw `thread/read` and `thread/resume` |
| Client notifications | `initialized` |
| Server notifications handled | `item/agentMessage/delta`, `item/commandExecution/outputDelta`, `item/reasoning/summaryTextDelta`, `item/reasoning/textDelta`, `item/plan/delta`, `item/started`, `item/completed`, `item/autoApprovalReview/completed`; `turn/started`, `turn/completed`, `turn/plan/updated`; `thread/tokenUsage/updated`, `thread/settings/updated`, `thread/goal/updated`, `thread/goal/cleared`, `thread/closed`; `account/rateLimits/updated`; `model/rerouted`; `mcpServer/startupStatus/updated`, `mcpServer/oauthLogin/completed`; `hook/completed`; `error` (with `willRetry` it becomes a retry row, otherwise it is the latest failure) |
| Server requests handled | `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`, `item/tool/requestUserInput`; `mcpServer/elicitation/request`; legacy `execCommandApproval` and `applyPatchApproval` (decisions `approved`, `approved_for_session`, `denied`, `abort`) |

### Spawn and handshake

1. **Command.** Run `codex app-server -c thread_unload_delay_secs=0 <launchArgs>`.
   - The `-c` is skipped under `--strict-config` on Codex versions below 0.154.
   - For external Codex, `T3CODE_CODEX_LAUNCH_ARGS` overrides the launch args (`apps/server/src/provider/codexLaunchArgs.ts`). Managed Codex removes that variable and supplies its own provider and auth-command flags; see [note 18](18-codex-adapter.md#managed-codex-home-and-credentials).
2. **Environment.**
   - `CODEX_INTERNAL_ORIGINATOR_OVERRIDE="T3 Code"`.
   - `CODEX_HOME`, from the configured homePath or a shadow home.
3. **Process control.** The process runs under AgentScope with `forceKillAfter` set to 2 s.
4. **One shared app-server per instance**, with providerSessionId `provider-session:provider-instance:<id>:shared`.
5. **`initialize`.**
   - `clientInfo` has name and title "T3 Code", plus a version.
   - capabilities are `{experimentalApi:true, optOutNotificationMethods:["turn/diff/updated"], extensions:{"io.modelcontextprotocol/ui":{mimeTypes:["text/html;profile=mcp-app"]}}}`.
   - The timeout is 30 s. "Already initialized" (-32600) is tolerated.
6. **Version check.** The version is parsed from `userAgent`. The compatibility check may refuse a known-broken version. Then `initialized` is sent.
7. **Context retention.** Codex 0.171 and later keep `additionalContext` across compaction. On older versions, after `turn/completed` the adapter re-injects the context with `thread/inject_items`.

### Thread config sent on start, resume and fork

- `tools.update_plan.enabled`
- `mcp_optional_startup_grace_ms: 10000`
- `features.concurrent_reasoning_summaries`
- `model_reasoning_effort`, when an effort is known *(corrected by note 18)*
- `shell_environment_policy.set.T3CODE_THREAD_ID`. The same variable goes into the env of each stdio MCP server in Codex's own config, as `mcp_servers.<name>.env.T3CODE_THREAD_ID`.
- `mcp_servers.t3-code`: `{url, tool_timeout_sec: 3900, http_headers: {Authorization}, disabled_tools: [t3_thread_wait, delegate_task]}`.
- `mcp_servers.t3-code-direct`:
  - header `t3-direct-tools: 1`
  - `enabled_tools` set to that same pair
  - `omit_tools_from: [code_mode, deferred]`
- User MCP servers as `mcp_servers.<name>`.
- `skills.config` for disabled skills.

The `mcp_servers.t3-code*` and user server entries are sent only when a T3 MCP session exists. Every `thread/start`, `thread/resume`, `thread/fork` and `turn/start` is preceded by `config/read {cwd, includeLayers: false}` *(corrected by note 18; the order of keys is in note 18, section 5.1)*.

### Per-turn parameters (`turn/start`)

`codexRuntimeModeTurnDefaults` maps runtime modes to policies:

| Runtime mode | approvalPolicy | approvalsReviewer | sandbox |
|---|---|---|---|
| approval-required | `untrusted` | `user` | readOnly |
| auto-accept-edits | `on-request` | `user` | workspaceWrite |
| auto | `on-request` | `auto_review` | workspaceWrite |
| full-access | granular: `mcp_elicitations: true`, everything else false | `user` | dangerFullAccess |

Every mode sends `approvalsReviewer` *(corrected by note 18)*. In full-access, a command approval is accepted automatically unless it carries network context or the runtime policy overrides the approval or sandbox policy *(corrected by note 18)*. `extraRoots` are appended to `writableRoots`.

The other turn parameters:

- `summary`: the configured `model_reasoning_summary`, or `"auto"`.
- `effort`: the selection, else the catalog default, else an override.
- `serviceTier`: omitted when subscription sharing is on.
- `collaborationMode`: `{mode: interactionMode, settings: {model, reasoning_effort}}`.
- `additionalContext`: T3 instructions, `t3_code_workspace`, and app notes marked `untrusted`.

### Lifecycle details

- **Rollback** (`apps/server/src/provider/CodexThreadRevert.ts`):
  1. Interrupt subagent turns first, with a 10 s limit.
  2. Require `historyMode: "paginated"`.
  3. Resume the thread if it is not loaded.
  4. Call `thread/turns/list` (descending, summary).
  5. Call `thread/revert {beforeTurnId}`.
- **Fork:** `thread/fork {excludeTurns, lastTurnId}`, then a revert by count if needed.
- **Resume errors:**
  - An error that says "archived" means `thread/unarchive`, then retry.
  - An error that says "is closing" means wait for `thread/closed`.
- **Goals:** `/goal` commands are handled locally, with goal holds. An orphan goal turn is paused and interrupted.
- **Subagents:** child threads are discovered from item notifications. When the spawn item names no model (always, for second-generation `subAgentActivity`), the model is read with raw `thread/read {includeTurns: false}`, falling back to `thread/resume {excludeTurns: true}`, with a 5 s limit and errors ignored. Upstream's test harness answers these reads itself with `model: null` *(corrected by note 18)*.
- **Errors:**
  - These map to `usage_limit`:
    - `codexErrorInfo` `usageLimitExceeded`
    - `rateLimitExceeded`
    - `responseTooManyFailedAttempts` with HTTP 429
  - The reset time comes from the rate-limit snapshot or is parsed from the message text.
- **Retries and Stop:** a capacity retry is tried up to 5 times. A Stop waits 10 s for confirmation.
- **Capabilities:** `CodexProviderCapabilitiesV2` is all true, with strong identity and native enforcement.
- **Protocol logger:**
  - Routes frames per thread.
  - Redacts keys whose names end in `authorization`, `apikey`, `token`, `password` or `secret`.
  - Also redacts the `env` and `http_headers` maps.

### Item mapping (Codex item to T3 turn item)

- `contextCompaction` → compaction.
- `userMessage` → in a root turn, no turn item: it clears the pending-prompt flag and completes a steer whose `clientUserMessageId` matches `clientId`. Only a child thread's second and later turns emit a user message *(corrected by note 18)*.
- `agentMessage` → assistant_message, by phase. `final_answer` is tracked, and asynchronous delivery is noted.
- `reasoning` → reasoning.
- `commandExecution` → command_execution.
- `fileChange` → file_change, with a git patch synthesized by the adapter.
- `mcpToolCall` and `dynamicToolCall` → dynamic_tool, with MCP app capture.
- `webSearch` → web_search.
- `plan` → proposed_plan; `turn/plan/updated` → todo_list.
- `imageGeneration` and `imageView` are handled.
- `collabAgentToolCall` and `subAgentActivity` → subagent.
- Deltas are coalesced every 50 ms, and every 400 ms for plans.

### Structural map of `CodexAdapterV2.ts` (10,360 lines)

| Lines | Contents |
|---|---|
| 1–185 | imports |
| 186–1100 | helpers, capabilities, policy, turn params |
| 1100–1713 | thread, goal, rollback and fork math; error classification; `ActiveCodexTurnContext` |
| 1714–2264 | client factory, thread config, spawn, protocol logger, create |
| 2265–2300 | adapter object |
| 2299–10358 | `openSession`, one closure |
| 2300–2530 | init, initialize, deadline, state |
| 2530–3600 | turn registry, startup phases, goals, command and tool tracking, terminalization |
| 3600–4320 | subagents |
| 4320–5545 | artifact builders, delta coalescers |
| 5545–7215 | notification and approval handlers |
| 7215–8256 | root terminal, goal holds, `finalizeCodexTurn` (7627–8013), capacity retry, `turn/completed` |
| 8256–8892 | goal commands, resume and unsubscribe, `startNativeTurn`, MCP apps |
| 8893–10345 | runtime methods; `interruptTurn` alone is about 460 lines (9357–9815) |

## 3. ACP

### Protocol surface (`packages/effect-acp`)

Schemas are generated from GitHub release assets of `agentclientprotocol/agent-client-protocol` (`schema.unstable.json`, `meta.unstable.json`), for both v2 and v1. The method lists below come from `src/_generated/meta.gen.ts`.

- **v2, agent methods (client to agent):**
  - `initialize`
  - `auth/login`, `auth/logout`
  - `providers/list`, `providers/set`, `providers/disable`
  - `session/new`, `session/set_config_option`, `session/prompt`, `session/cancel`, `session/list`, `session/delete`, `session/fork`, `session/resume`, `session/close`
  - `mcp/message`
  - `nes/*`, `document/*`
- **v2, client methods (agent to client):**
  - `session/request_permission`, `session/update`
  - `mcp/connect`, `mcp/message`, `mcp/disconnect`
  - `elicitation/create`, `elicitation/complete`
- **v1 additions:**
  - `authenticate`, `logout`
  - `session/load`, `session/set_model`, `session/set_mode`
  - `session/elicitation`, `_session/elicitation`
  - `fs/read_text_file`, `fs/write_text_file`
  - `terminal/create`, `terminal/output`, `terminal/release`, `terminal/wait_for_exit`, `terminal/kill`

### Negotiation and wire format

- **One `initialize` carries both shapes:** v2 `{protocolVersion: 2, info, capabilities}` and v1 `{clientCapabilities, clientInfo}`.
  - The generation is chosen by `"info" in response`, not by the version number, because Antigravity reports 2 with a v1 shape.
- **Request ids:** typed request ids start at 2^30, which fits the Kotlin SDK's `Int` ids. Extension request ids count up from 1. Requests are tracked with `$t3:jsonrpc:` identities (`acpRequestIdentity`).
- **Framing:** frames carry `jsonrpc: "2.0"` and are NDJSON.
- **Strict parser** (`makeStrictNdJsonRpcParser`, `src/protocol.ts` about 200–240):
  - The stock `ndJsonRpc` skips non-JSON lines. This parser runs every non-blank line through the strict JSON-RPC codec, so a malformed agent line ends the session.
  - It splits only at the last newline in each chunk, to avoid quadratic re-splitting.
  - Every message in a batch line is charged the whole line length.
  - A truncated final line is ignored at `end()`, so the exit status can explain the crash.
- **Prompt completion:** a v2 prompt completes on a `session/update` `state_update` that reports idle.
- **Generation in the recordings:** all 40 ACP recordings negotiate v1 (no `info` in the response; kiro answers `protocolVersion: 2` with the v1 shape), so none of the v2 paths is recorded *(corrected by note 21)*.
- **Default client capabilities** (`packages/provider-acp/src/server/AcpSessionRuntime.ts` about 1905–1919):
  - `fs.readTextFile` and `fs.writeTextFile` false, and `terminal` false, unless a flavor overrides them.
  - `session: {..., notices: {}, compaction: {}}` always.
  - `auth`, `elicitation` and `_meta` only when a flavor provides them. This is true of `AcpSessionRuntime` alone, but the generic adapter always passes `elicitation: {form: {}}` (plus `url: {}` with `onUrlElicitation`), sets `fs` and `terminal` from the flavor's client file system and terminals, and sends `clientInfo` `{name: "t3-code", version: "0.0.0"}` (`adapter.ts` 3745–3785) *(corrected by note 21)*.

### Generic adapter (`packages/provider-acp/src/server/adapter.ts`, 13,352 lines)

- **Flavor interface:** `AcpAdapterV2Flavor` (459–856), with about 80 hooks. Kiro, Fx and Antigravity are flavors.
- **Capabilities:** `AcpProviderCapabilitiesV2` (1003–1097) is conservative.
  - No fork or snapshot by default.
  - `providerCanRollbackConversation: false`. The adapter's rollback starts a new agent process and a new session and returns `messages: []`; whether orchestration replays history afterwards was not traced *(corrected by note 21)*.
  - Weak turn and item ids.
  - Enforcement is `client-boundary`.

  `negotiatedCapabilities` turns on loadSession, fork and model switching from the agent's advertisements.
- **Body map** (`makeAcpAdapterV2` from about 2671 to the end; from the outline only):
  - text segments, steering
  - subagents: transcript followers and native children
  - background work, post-settle continuations
  - `handleSessionUpdate` (~7607), approvals (~8164), user input
  - runtime handlers (9077–9593)
  - spawn, restart and replacement runtime (9610–9922)
  - `configureSession` (9990–10283); 10283–10528 is the provider session record and the turn-end helpers *(corrected by note 21)*
  - `finalizeTurn` (~10528), a prompt inactivity watchdog, `followPrompt` (~11173)
  - `startTurn` (11505–11964), `steerWithPrompt`
- **`AcpSessionRuntime.ts`** (3,285 lines) handles process control: Linux cgroup leases, a POSIX process-tree ownership ledger, and `taskkill` on Windows.

### Permission policy (`packages/provider-acp/src/server/clientPolicy.ts`)

- Reads are always allowed.
- approval-required asks or denies.
- workspaceWrite allows edits only inside the canonical roots. Roots are canonicalised with realpath, symlinks are handled, and anything that cannot be resolved is denied.
- dangerFullAccess allows everything.
- auto-accept-edits allows edits inside the workspace and asks otherwise.
- An approved execute grants terminals for the turn or the session.

### MCP hand-off to ACP agents

There are three routes:

1. **Stdio bridge.** Spawns the T3 executable's `acp-mcp-bridge` subcommand with:
   - `T3_ACP_MCP_ENDPOINT`
   - `T3_ACP_MCP_AUTHORIZATION`
   - `T3_ACP_MCP_TOOL_EXPOSURE`
   - `ELECTRON_RUN_AS_NODE=1`
2. **MCP-over-ACP.** `{type: "acp", name: "t3-code", serverId: "t3-code"}`, used when the agent advertises `mcpCapabilities.acp` (`mcpOverAcpBridge.ts`).
3. **HTTP.** Used only when the flavor opts in with `mcpOverHttp` and the agent advertises it. HTTP entries are filtered out unless advertised.

The process env adds `T3CODE_THREAD_ID` and the `T3_ACP_MCP_*` variables. Gateway servers live at `<endpoint>/up/<name>`.

### Registry (`packages/provider-acp-registry`)

- **Index:** `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`.
- **Distributions:**
  - binary: a raw file, `tar.gz`, `tar.bz2` or `zip`, with an optional sha256
  - npx: an exact version, installed with `npm install --global <pkg> --prefix`
  - uvx: installed with `uv tool install --force`
- **Preference order:** binary, then npx, then uvx.
- **Install location:** the provider status cache dir `acp-registry`, with receipts and install locks.
- **"Strict compliance"** is a policy in the docs: no agent-id checks in the generic adapter. In code, the only matching hit is the strict NDJSON parser above.
- **Agent-id exceptions** that remain in `src/server/adapter.ts`:
  - Devin, Copilot, Kimi
  - claude-acp, which sets `CLAUDE_AGENT_ACP_EXPERIMENTAL_V2=1`
  - Droid, GLM
  - Mistral Vibe: -31001 `_session/retrying`
  - Hermes, detected via the agentInfo name
  - OpenCode, OMP, agy

## 4. Provider instances, catalogs and manifest

- **Secrets and restarts.** `apps/server/src/provider/ProviderInstanceRegistry.ts` resolves secrets via SecretResolver.
  - Presentation-only changes (displayName, accentColor, usageAccess) do not restart an instance.
  - Any other change does.
- **Environment.** `mergeProviderInstanceEnvironment` (`packages/provider-core/src/server/instanceEnvironment.ts`):
  - strips AppImage variables
  - applies per-instance variables, upper-casing names on Windows
  - deletes an inherited variable when its secret is unresolved

  `withVendorCliInstallPath` appends vendor install dirs to PATH.
- **Model manifest** (`apps/server/src/provider/model-manifest.json`, `ModelManifest.ts`):
  - Shape: `{version: 1, updatedAt, compatibility (ranges per driver and a T3 range), currentModels, providers: {codex, claudeAgent, antigravity}}`.
  - Models: `{slug, name, status, adapter.minVersion}`.
  - The remote copy is on raw.githubusercontent.com, pingdotgg/t3code main.
  - TTL is 1 h, or 5 min on demand. A disk cache lives in stateDir.
  - The newer `updatedAt` wins. A downloaded manifest is used unless it is older than the current one; the disk cache is skipped only when the bundled manifest is strictly newer (`ModelManifest.ts` 224–277).
  - A failed or undecodable download is not retried for 5 min. The fetch times out after 10 s. Nothing is fetched while `enableProviderUpdateChecks` is off.
  - Every Claude provider check calls `refreshInBackground` first. `refreshProviders` with `modelCatalogOnly` awaits `refreshOnDemand`, and with `refreshModels` awaits `forceRefresh` (`ProviderRegistry.ts` 979, 1444, 1471; `ws.ts` 3321).
- **Codex model options.** `apps/server/src/codexModelOptions.ts` is a 14-line mapping.
- **Updates.** `packages/provider-core/src/server/maintenanceResolver.ts` (1,648 lines) works out who owns an install from the executable path (npm, pnpm, bun, Vite+, Homebrew or mise; nix is manual), or uses a `managedUpdate`. I read it by grep only. `providerMaintenanceRunner.ts:644–736` drains executions for same-driver instances sharing the installer lock, rechecks ownership, then releases the gate before verifying. The Claude adapter holds the lease only while opening a query (`ClaudeAdapterV2.ts:15136–15166`); text generation holds one for its whole call (`TextGeneration.ts:169`). `ProviderRegistry.ts:975–1059` forces the manifest refresh, runs any selected-instance post-update hook, then invalidates and refreshes the enabled instances of that driver (plus the selected instance if disabled). Only the selected instance's fresh snapshot is used to verify the command.
- **Built-in drivers** (`apps/server/src/provider/builtInDrivers.ts`): Codex, Claude, Cursor, Fx, OpenCode, Antigravity, Kiro, Pi, Muse, AcpRegistry.
- **Deterministic ids** (`packages/provider-core/src/server/IdAllocator.ts`):
  - `joinId` with `encodeURIComponent`, for example `turn-item:provider:codex:native-item:<id>`.
  - Subagent threads use `sha256(legacy)[0:16]`.
  - Some ids are random UUIDs.

## 5. Secondary providers

| Provider | Transport | JS-only dependency | Droppable? |
|---|---|---|---|
| Cursor (`packages/provider-cursor`) | `@cursor/sdk` 1.5.5 in a `__cursor-sdk-worker` subprocess | Yes | Yes. A port needs a Node sidecar or a reverse-engineered protocol |
| OpenCode (`packages/provider-opencode`) | `@opencode-ai/sdk` + `@opencode/client/protocol` 2.0.28, HTTP + SSE (`/api/event`); v1 adapter 4,687 lines, v2 5,964 | SDK is JS, protocol is HTTP | Yes. Portable *(inferred)* |
| Pi (`packages/provider-pi`) | Its own stdio LF JSON RPC (`src/server/rpc.ts`) | No | Yes. Small |
| Muse (`packages/provider-muse`) | `@muse-code/sdk` 1.4.6 (`spawnMspConnection`) | Yes | Yes |
| Kiro, Fx (`packages/provider-kiro`, `packages/provider-fx`) | ACP flavors on `makeAcpAdapterV2` | No | Yes. Cheap once ACP exists |
| Antigravity (`apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts`, 428 lines, + `apps/server/src/provider/acp/*`) | ACP flavor | No | Yes. Cheap once ACP exists, but it is in the model manifest |

None of these touches the core.

## 6. Fixtures

Fixtures live in `apps/server/src/orchestration-v2/testkit/fixtures/<scenario>/`.

### Codex transcripts (`codex_transcript.ndjson`)

There are 28 of them, 37–944 lines each.

- **Format:**
  - first, `transcript_start` `{provider, protocol: "codex.app-server", version, scenario, metadata}`; `version` is `"0.156.1"` in all but `command_output_streaming`, which was recorded on `"0.157.0"` *(corrected by note 18)*
  - then `expect_outbound` and `emit_inbound` lines, each `{label, frame, afterMs?}`
  - last, `runtime_exit`
- **Matching** (`packages/effect-codex-app-server/src/replay.ts`) is strictly linear and includes literal request ids.
- **Normalizations before comparison:**
  - `clientInfo.version` is ignored.
  - `turn/start` drops `approvalPolicy` `never` or granular, and the `dangerFullAccess` sandbox. `developer_instructions` are ignored.
  - `config/read` drops `cwd`.
  - `thread/start`, `thread/resume` and `thread/fork` drop:
    - `cwd`, `model`
    - `mcp_servers*`
    - the `T3CODE_THREAD_ID` key
    - recorder keys
    - `threadSource: "user"`
  - "Context handoff" summaries are masked.

### ACP registry transcripts (`registry_transcript.ndjson`)

There are 13 of them, and 11 fx and 16 kiro transcripts in the same format, so 40 ACP recordings in all, every one replayed by `acp-replay-agent.ts` *(corrected by note 21)*.

- **Format:** logical frames `{kind: request|response|notification, method, params|result}` with `"<any>"` wildcards and no ids.
- **Replay:** a fake agent subprocess, `apps/server/scripts/acp-replay-agent.ts` (329 lines).
- **Provenance:** some are hand-written and labelled "protocol-semantic-fixture".

### Expected outputs and inputs

- Expected outputs (`*_output.ts`, for example `simple/codex_output.ts`) are semantic TS assertions, not golden event dumps.
- Inputs are in `input.ts`.

## 7. Traps

### Codex wire and threads

- **Request order and ids.** Frames have no `jsonrpc` field. Request ids and order must match the transcripts exactly.
- **Initialize.** Codex rejects a second `initialize`.
- **Thread state errors:**
  - -32600 "already has an active writer" maps to `ThreadInUse`.
  - "thread not found:" means resume, then retry.
  - "archived" means unarchive and retry.
  - "is closing" means wait for `thread/closed`.
- **Turn start:**
  - A lone UTF-16 surrogate in input hangs `turn/start`, so sanitize it.
  - `turn/start` can be acknowledged before the user message is recorded (`promptDropped`).

### Codex ordering

- **Notifications vs turn registration:** notifications can arrive before the turn is registered, so retry the lookup.
- **Interrupted starts:** a late `turn/started` after an interrupted start must still register.
- **Steers:** register a steer before you send it.

### Codex background work

- Background command deltas arrive after the turn settles.
- Unloading a thread kills its terminals without emitting completion events.
- `turn/interrupt` leaves unified-exec commands running, so terminate them explicitly.

### Codex usage, errors and MCP

- Compaction resets `last` token usage.
- Error enums are open. An unknown error code must not drop `turn/completed`.
- MCP startup status arrives before any turn context exists.

### Codex goals

Goal turns start within milliseconds. An orphan goal turn is paused and interrupted.

### ACP agents

- **Kiro 2.27.1** drops an early cancel.
- **codex-acp 1.2.0 and pi-acp** drop HTTP MCP.
- **Copilot** rejects stdio MCP.
- **Antigravity** reports protocol version 2 with a v1 response shape.
- **Malformed lines:** any malformed NDJSON line from an agent ends the session.

### General

- Events emitted during `openSession` are invisible to orchestration.
- `prompt_suggestion.updated` can arrive after the root turn has finished.
- Random-UUID ids need masking in any replay comparison.

## 8. What a Rust port of this area needs

All sizes are *inferred* estimates, in Rust lines of code.

1. **provider-core types:** adapter trait, event and error enums, capabilities, driver and instance traits, selection transitions, IdAllocator. About 2k LOC.
2. **Codex JSON-RPC client:** NDJSON framing, overload and cancel handling, stderr tail, version gate. About 1k LOC. Take the types from the `codex-app-server-protocol` crate at the pinned ref and apply the same patches.
3. **Codex adapter:** 6–8k LOC. The main pieces are the turn registry and terminalization, subagents, coalescers, approvals, rollback and fork, goals, and interrupt.
4. **Codex replay harness** with the same normalizations: about 1k LOC.
5. **ACP client:** v1 and v2 negotiation, strict parser, two id spaces. About 2k LOC plus generated types, for example via typify from the published schemas.
6. **Generic ACP adapter and session runtime:** includes process control (cgroups, process tree), client policy and the MCP bridge. 8–10k LOC.
7. **Registry installer:** about 2k LOC.
8. **Instance registry, manifest, maintenance resolver and auth:** 4–6k LOC.
9. **Secondary providers, last:** Kiro, Fx and Antigravity as flavors; OpenCode and Pi only if wanted.

Total: roughly 26–33k LOC.

## 9. Open questions

1. **Oracle for expected outputs.** They are TS assertions, not event dumps. Do we produce golden event streams from the TS server, or port the assertions?
2. **Methods outside the schema.** Answered by note 18: `thread/backgroundTerminals/list {threadId, cursor?}`, and `thread/sample {threadId, expectedTurnId, prompt, effort: "low"}`.
3. **Unread framework code.** What do `ProviderRegistry.ts` (1,615 lines), the maintenance runner, `runtimeModel.ts` (1,876 lines) and the auth service do?
4. **Shipping `acp-mcp-bridge`.** How does a Rust binary provide it? Today it is an Electron-as-Node subcommand.
5. **Interrupt and finalize edge cases.** The Codex `interruptTurn` and `finalizeCodexTurn` are covered by note 18 (sections 13 and 14). The ACP `finalizeTurn` and `interruptTurn` are covered by note 21 (sections 12 and 17).
6. **Agent-id exceptions.** Do we keep the roughly 11 exceptions in the registry adapter, or move them into flavors?
7. **Minimum Codex version.** Fixtures were recorded on 0.156.1 (one on 0.157.0), and the code has version gates at 0.154 and 0.171.
