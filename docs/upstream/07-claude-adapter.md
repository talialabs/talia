> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's, except in section 13.

# Claude adapter: SDK surface, session lifecycle, event mapping, permissions, replay fixtures
- Source: pingdotgg/t3code, read at 5c94125ba on 2026-12-07; corrected against e6cb4d2b65 on 2026-12-21
- Pass: first pass (the middle of the adapter was later read line by line; see note 08)

All paths below are relative to the upstream repo root. "CAV2" (the old file name) means `apps/server/src/orchestration-v2/Adapters/ClaudeAdapter.ts` (18,472 lines at the pin). Bare line numbers refer to it. "Support" means `ClaudeAdapterSupport.ts` next to it.

How to read the markings: this note was written without reading the SDK, and its first version said the SDK source was not in the checkout. That was wrong: once dependencies are installed it is under `node_modules/.pnpm/@anthropic-ai+claude-agent-sdk@0.3.321_*/`, with a documented type file. [Note 20](20-claude-cli-wire.md) read it and captured real CLI traffic. The wire names in sections 2.3 and 2.4 have been corrected from that note and are marked **confirmed** (read in the SDK and seen in a capture) or **SDK** (read in the SDK only). Statements still marked "inferred" elsewhere in this note were concluded from usage and not read in code. For anything about the wire, note 20 is the reference.

---

## Changed since 5c94125b

The SDK is the same (`@anthropic-ai/claude-agent-sdk` 0.3.321, unpatched), so wire shapes are the same; what upstream asks of it changed. The 42 Claude replay transcripts are byte-identical. `verifier/expected/claudeAgent/` was generated at 5c94125b and does not show the changes below.

- **Files.** `ClaudeAdapterV2.ts` is `ClaudeAdapter.ts`. New beside it: `ClaudeAdapterSupport.ts` (capabilities, the query runner's types, errors, launch-arg settings), `ClaudeModeAvailability.ts`, `claudePreparedCompaction.ts`, `claudeAutoMemoryRollback.ts`, `ClaudeQueryFake.ts`. `promptSuggestion.ts` is now `packages/provider-core/src/server/promptSuggestion.ts`. Testkit and fixtures are in `apps/server/testkit/`, replay tests in `apps/server/replays/`.
- **Tool calls start from the stream**, at `content_block_start`, not at the `assistant` snapshot.
- **Text of an abandoned API attempt is withdrawn** (status `cancelled`, empty text).
- **The "connecting" startup phase is gone**; `getContextUsage` breakdowns are gone.
- **Steering**: the steer is offered first; foreground tools are moved to the background afterwards.
- **Resume**: a missing or empty transcript now fails `resumeThread` for every thread, not only imported ones. The resume prompt is a text-block array.
- **Rollback and fork** resolve cursors through compacted transcript copies; rollback also undoes the removed turns' auto-memory writes.
- **Process replacement**: also for a changed `promptSuggestions` option, a changed environment, or a live model switch the CLI refuses.
- **New**: background compaction (off by default), prompt suggestions (on by default), session cron jobs as background work, CLI-initiated model switches, MCP startup-failure reports instead of sign-in notices.
- **Errors**: usage limits are tracked per limit type and `turn.terminal` carries `modelCooldown`; deny replies carry the user's feedback.

## The plain path at the pin

Everything here is in CAV2 unless a file is named. The order is the order of the code.

**Open and resume.**
1. `openSession` (6859) starts no process. It makes the event queue and the per-session state.
2. `ensureThread` (17672–17704) allocates a fresh uuid as the native session id and returns a provider thread (`makeProviderThread`, 3267).
3. `resumeThread` (17705–17787), after a restart: if no live process holds the session, look for `<CLAUDE_CONFIG_DIR or ~/.claude>/projects/*/<id>.jsonl` (`claudeTranscriptState`, 17084–17129: `conversation`, `empty`, `missing`, `unreadable`). Fail on `empty`, `missing`, a session the CLI already reported as not found, or `unreadable` for an imported session. On `conversation`, mark the session as opened. Return the thread with status `idle`.

**Start a turn** (`startTurn`, 16178–16748).
1. Prompt uuid: fresh, or null for a provider continuation turn. Native turn id `turn:{attemptId}`; `providerTurnId` is derived from it.
2. Fail with `previous_turn_active` if a turn is active.
3. Seed per-session state from the provider thread: attachment budget, delivered app context, applied title, goal.
4. Query policy (`queryPolicyForTurn`, 6936; section 5).
5. User message: `{type:"user", message:{role:"user", content}, parent_tool_use_id:null, uuid}`. For plain text `content` is a string (`makeClaudeUserMessage`, 3496–3540); attachments and skills make it an array (3760). A resume turn sends `[{type:"text", text:"Continue from where you left off."}]` (1482, 16297–16306).
6. `openQuery` (15545–16177, below), then `applySessionTitle` (7917).
7. Attach: set the active turn, claim the live query (fail the start if the process already exited), emit `provider_turn.updated` `running` (16441–16527).
8. Offer the message (16550–16553). Resume and continuation turns instead take the message lock and drain the wake buffer first (16555–16718); a resume then offers (16719–16724), a continuation with nothing buffered completes at once.

Any failure is `ProviderAdapterTurnStartError`.

**Open or reuse the process** (adapter `openQuery`, 15545–16177).
- Reuse the live query when: same native thread, same query-policy key (`claudeEffectiveQueryPolicyKey`, 4257: workspace, environment, policy, allowedTools, mcpServers, skill settings), not stopping, not a resume turn, and the selection is the same or can be applied live (15701–15753).
- Otherwise close the old one and open a new one. If the old one still runs background work, fail instead (15755–15765).
- `shouldResume` = head pinned, or opened before, or the thread has provider turns (15831–15836). It chooses `resume` over `sessionId` in the options.
- Options: `makeClaudeQueryOptions` (2691–2939), called at 15843–15897; note 20 gives the command line.
- Consume `messages` on its own fiber, one frame at a time under the message lock (16026–16137). Per frame: record root assistant/user uuids; adopt a different `session_id` from `init`; from the first `init` take `permissionMode`, `capabilities`, `claude_code_version`; from every `init` or `status` take `permissionMode`; then route it (`handleSdkMessage`, 14647).
- When the stream ends (16138–16170): finalize the turn as `interrupted` if T3 stopped the process or interrupted the turn, else `failed` with a `transport_error` (`finalizeActiveTurnAfterQueryExit`, 11829–11885).

**The runner** (`makeClaudeQueryRunner`, 1635; `openQuery` 1772–2385).
- Only for a resume turn (`input.resume`, not merely `--resume`): read the history, pick `resumeSessionAt` (`claudeResumeSessionAt`, 1484), set `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` and `CLAUDE_CODE_RESUME_REASON=user_resume` unless the history ends on a failed request (1791–1832).
- Spawn and `query()` (1867–1951), then `initializationResult()` and `setMcpServers` if there are MCP servers (1956–2001).
- `open` retries an MCP registration timeout once, then a third time with only T3's MCP server (2386–2430).

**Echo gate** (`handleSdkMessage`, 14647–14796; section 4.2). A resume or continuation turn starts confirmed.

**Text and thinking** (`handleSdkMessageFrame`, 13002–13172; root `stream_event` only).
- `message_start`: remember `message.id`, reset the block maps, end still-streamed tool calls as `failed`, emit context usage.
- `content_block_start` text / thinking: item id `{msgId}:text:{n}` / `{msgId}:thinking:{n}`, n counted per message.
- `text_delta` / `thinking_delta`: append to the coalescer. It flushes every 50 ms, one timer for all items, and each update carries the whole text so far (`ProviderTextDeltaCoalescer.ts`). Each update is `node.updated`, `message.updated`, `turn_item.updated` (`publishAssistantArtifacts`, 10917; `buildAssistantArtifacts`, 5686; `streaming` is true while `running`).
- `content_block_stop`: complete the item.
- `message_stop`: mark the message as possibly abandoned. Later non-blank text from another message withdraws its unsnapshotted items (`withdrawAbandonedText`, 10986–11021); `result` clears the mark (13175).
- The `assistant` snapshot (13181–13270) completes the streamed item with the snapshot's text. Text that never streamed becomes one item keyed by the frame's `uuid` (14259–14276).
- If no text item was emitted at all, the `result` text is used as a fallback (14313–14336, 11409–11448).

**Tool calls.**
- Start at `content_block_start` of `tool_use`, `server_tool_use` or `mcp_tool_use`, except `Agent` and `TodoWrite` (13100–13121); the item id is the tool_use id. `input_json_delta` is scanned until one displayable field is found (13122–13146).
- The `assistant` snapshot supplies the full input and presentation (14004–14050; `ensureToolCallStarted`, 10158). `TodoWrite` also emits a `todo_list` plan.
- `tool_result` settles the call (14060–14139; `settleToolCall`, 10468): status is `cancelled`/`interrupted` from `tool_result_meta`, else `failed` on error (`interrupted` if the user's stop rejected it), else `completed`.
- Kinds: section 4.4. Item payloads: `buildToolCallArtifacts` (8596).
- A turn that ends ends its open calls (11383–11407).

**Permission requests** (`canUseTool`, 14798–15062; section 5). `buildApprovalRequestArtifacts` (10708) makes a node, a runtime request and a turn item; the callback waits on a deferred that `respondToRuntimeRequest` (18173–18219) resolves. An aborted signal is `cancel` and the card is cancelled (`cancelWithdrawnRequest`, 10826).

**Interrupt** (`interruptTurn`, 16750–16841). Require the live query and that this turn is active. Mark the turn interrupted, `query.interrupt()` (10 s), `query.close()`, wait up to 10 s for the process to exit, else `ProviderAdapterInterruptTimeoutError` with the turn left open. The turn is settled by the `result` or by the stream ending, not by `interruptTurn`. With `requestRuntimeRestart` and no active turn, only close the process.

**End of turn** (`result`, 14338–14536).
1. Report MCP startup failures; re-emit usage if the result named a new context window.
2. A steered turn's `aborted_streaming`/`aborted_tools` result does not end it (14350–14370).
3. Classify usage limits, build the failure (`providerFailureFromResult`, 5579), pick the status (`terminalStatusFromResult`, 5372; `interrupted` wins).
4. A successful result with steers still pending is held (14496–14516).
5. `finalizeActiveTurn` (11291–11742): flush text (or cut it off as `interrupted`), settle steers, compaction and tool calls, then emit in order `provider_turn.updated`, `provider_thread.updated` (status `active` if completed, else `idle`; roster of background tasks), `turn.terminal`; clear the active turn.

A turn that gets no sign of the API for 10 minutes (`PROVIDER_RETRY_BUDGET_MS`) is failed (7821–7916, 12878–12917). `system/api_retry` shows a running retry item (13552–13604).

**Usage.** `message_start` sets the usage, `message_delta` merges into it (`mergeClaudeStreamUsage`, 448), `conversation_reset` and `compact_boundary` reset it. Each change emits `provider_turn.updated` with `tokenUsage` (`emitContextUsage`, 7677–7780; `claudeProviderTurnTokenUsage`, 406). The turn's totals are `normalizeClaudeTurnTokenUsage(result, …)` in `apps/server/src/provider/ClaudeTurnTokenUsage.ts`, set in `finalizeActiveTurn` (11573–11590).

**Resume after a restart** is `resumeThread`, then `startTurn` with `shouldResume` true. A *resume turn* (`resumeTurn` → `startTurn` with `resume:true` and empty text, `ProviderAdapter.ts:687–694`) additionally sends the resume prompt and sets the runner's `resume` flag.

---

## 1. Summary

- **Two kinds of SDK use.** T3 uses `@anthropic-ai/claude-agent-sdk` ^0.3.321 (`apps/server/package.json`) for two things:
  - a live `query()` session that talks to the `claude` CLI over stream-json;
  - four transcript-file utilities (`getSessionMessages`, `forkSession`, `getSubagentMessages`, `resolveSettings`) that never talk to the CLI process (inferred from usage).
- **Fixtures sit at the SDK level, not the wire level.** They are recorded against a fake `ClaudeAgentSdkQueryRunner` service (`ClaudeQueryRunner`, around 960; the service is in Support 291–345). About 90% of inbound frames are raw CLI stdout messages that pass through unchanged. Outbound frames are pseudo-frames (`query.open`, `prompt.offer`, `permission.response`, …). The real runner (`makeClaudeQueryRunner`, 1635–2515) is never exercised by replay.
- **Most of the code is semantics, not transport.** Transport and launch account for roughly 2.5k lines. The rest covers:
  - the prompt-echo gate;
  - wake buffering for background work that continues after a turn;
  - subagent and workflow trees;
  - steering acknowledgement;
  - todo and task lists;
  - failure classification.
- **T3's MCP server is injected as a remote HTTP server.** It is named `t3-code` and carries a Bearer `Authorization` header. It is delivered through the `setMcpServers` control request after initialize, never on argv. There is no in-process SDK MCP server.
- **Permissions are a policy→mode mapping plus `canUseTool`.** The callback also captures AskUserQuestion answers, intercepts ExitPlanMode as a proposed plan, and handles MCP elicitation and the `resume_return` user dialog.

Stack note: the code is Effect-TS. Per-session state lives in Refs and Maps inside one large `openSession` closure. `sdkMessageLock` serialises frame handling and `selectionApplyLock` serialises model changes.

---

## 2. SDK surface used (exhaustive)

### 2.1 Imports (around CAV2:69–99)
- **Functions:** `query`, `forkSession`, `getSessionMessages`, `getSubagentMessages`, `resolveSettings`.
- **Types:** `CanUseTool`, `ElicitationRequest`, `ElicitationResult`, `EffortLevel`, `ForkSessionOptions`, `ForkSessionResult`, `HookCallback`, `McpServerStatus`, `Options`, `PermissionMode`, `PermissionResult`, `PermissionUpdate`, `Query`, `Settings`, `SpawnOptions`, `SpawnedProcess`, `SDKAssistantMessage`, `SDKControlGetContextUsageResponse`, `SDKAPIRetryMessage`, `SDKMessage`, `SDKRateLimitInfo`, `SDKResultMessage`, `SDKUserMessage`.
- **From `sdk-tools`:** `AskUserQuestionInput`, `WebSearchOutput`.

### 2.2 Other SDK users
- **`apps/server/src/provider/ClaudeProvider.ts` (capability probe).**
  - Calls `query`, then `initializationResult()`, `usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET({skipBehaviors:true})` and an undeclared `getSettings`.
  - Probe options (266–304; launch-arg `--settings` that set auth variables go in a temporary 0600 file, and the probe also reads `settingsBaseUrl`): `persistSession:false`, `settings:{disableAllHooks:true}`, `allowedTools:[]`, `mcpServers:{}`, `strictMcpConfig`, env `ENABLE_CLAUDEAI_MCP_SERVERS=false` and `CLAUDE_CODE_AUTO_CONNECT_IDE=0`. It also sets `settingSources`, `abortController`, `stderr` and `executableArgs`.
  - The prompt is an async generator that never yields.
  - It reads `init.account` (email, subscriptionType, tokenSource, apiKeySource, apiProvider), `init.commands` and `init.models`.
  - The version comes from `claude --version`, run alongside the probe. Auth status comes from the init account.
- **`apps/server/src/provider/ClaudeCodeModelRoutes.ts`** uses `resolveSettings`.
- **Type-only imports** appear in `ClaudeModelCatalog.ts`, `claudeUsageLimits.ts` and `ClaudeTurnTokenUsage.ts` (all in `apps/server/src/provider/`).
- **`apps/server/src/claudeHistoryWorker.ts` and `apps/server/src/claude-history-worker.ts`** run `forkSession` and `getSessionMessages` in a separate Node process (`__claude-history` or the worker .mjs, with `ELECTRON_RUN_AS_NODE=1`). This is needed when `CLAUDE_CONFIG_DIR` differs from the host's, because the SDK reads `process.env`.

### 2.3 Query session interface
The interface is `ClaudeAgentSdkQuerySession` (Support 189–248), implemented in the runner's `openQuery` (2107–2385). Besides the calls below it has `autoCompactThreshold`, `claimBackgroundCompaction`, `exited` and `unavailableMcpServers`.

| SDK item | Where | CLI stream-json equivalent |
|---|---|---|
| `query({prompt: AsyncIterable<SDKUserMessage>, options})` | runner `openQuery` 1942–1951; probe | Spawn `claude` with stream-json in and out, then write an `initialize` control_request (**confirmed**) |
| `messages` stream | 2040–2106 | stdout lines, minus control messages and the `system/session_state_changed` frames marked `sdk_host_only`, which the SDK keeps to itself (**confirmed**; every such frame in the captures has the mark) |
| `offer(SDKUserMessage)` → pushed to the prompt queue that is the async-iterable prompt. Fields: `uuid`, `priority` (`"next"` for steers), `parent_tool_use_id:null` | 2107–2129; steer 16843–17028 | stdin `{"type":"user","message":…,"parent_tool_use_id":null,"uuid":…,"priority":…}`, written as offered (**confirmed**) |
| `setModel(model)` | runner | control_request `set_model {model}` → `{model}` (**confirmed**). Just before the reply the CLI writes a replayed `<local-command-stdout>` user frame |
| `applyFlagSettings({effortLevel, fastMode, ultracode})` | runner | `apply_flag_settings {settings}` → empty success (**confirmed**) |
| `setPermissionMode(mode)` | runner | `set_permission_mode {mode}` → `{mode}`, then `system/status {status:null, permissionMode}` (**confirmed**) |
| `interrupt()` | 16750–16841 | `interrupt` → `{still_queued}`, answered before the turn's closing frames (**confirmed**) |
| `stopTask(taskId)` | runner | `stop_task {task_id}` → `{}` (**confirmed**) |
| `backgroundTasks(toolUseId)` | 11130 (after a steer) | `background_tasks {tool_use_id}` → `{backgrounded:true}` (**confirmed**) |
| `mcpServerStatus()` | runner | `mcp_status` → `{mcpServers:[…]}` (**confirmed**) |
| `setMcpServers(servers)` | after init, 90 s timeout | `mcp_set_servers {servers}` → `{added, removed, errors}` (**confirmed**) |
| `reconnectMcpServer(name)` | mcpSignIn | `mcp_reconnect {serverName}` (**confirmed**, error reply only) |
| `get_context_usage` | only to learn the auto-compact threshold, with background compaction on (7715–7760, 15 s); the breakdown after a result is gone | `get_context_usage {detail}` (**confirmed**) |
| `readMcpResource(server, uri)` | mcpApps | `mcp_read_resource {serverName, uri}` (**confirmed**, error reply only) |
| `initializationResult()` | runner and probe; 5 min boot timeout | the `response` of the initialize control_response (account, commands, models, …) (**confirmed**) |
| `usage_EXPERIMENTAL_…({skipBehaviors:true})`, `getSettings` | probe only | `get_usage {skip_behaviors:true}` and `get_settings` (**confirmed**) |
| raw `{subtype:"rename_session", title, source:"host"}` (`renameSession`) | `sendClaudeControlRequest` 1017–1036 | **confirmed**; followed by `system/session_title_changed` |
| raw `{subtype:"mcp_call", tool, arguments, result_not_for_model:true}` (`callMcpTool`) | same | **confirmed** → `{content}` |
| raw `{subtype:"list_permission_rules"}` → `{state:{rules:[{behavior, rule, notInEffect}], errors}}` | same | **confirmed** (with no rules: `{state:{rules:[], workspaceDirectories, originalCwd, managedOnly, fileReach}}`) |
| raw `{subtype:"mcp_authenticate", serverName}` → `{authUrl, requiresUserAction}` | same | **confirmed** request, error reply only |
| raw `{subtype:"mcp_oauth_callback_url", serverName, callbackUrl}` | same | verified in upstream's code; not captured |
| `close()` / `[Symbol.asyncDispose]` | interrupt, stop | Close stdin; the SDK then sends SIGTERM after 2 s and SIGKILL 5 s later (**SDK**). T3 kills the process group itself |
| `canUseTool` callback | 14798–15065 | inbound control_request `can_use_tool`, answered with a control_response (**confirmed**). AskUserQuestion and ExitPlanMode arrive this way even in bypass mode |
| `onElicitation` | 15067–15230 | inbound `elicitation` (**confirmed**) |
| `onUserDialog` + `supportedDialogKinds:["resume_return"]` | 15232–15320 | `supportedDialogKinds` goes in `initialize` (**confirmed**); the dialog is an inbound `request_user_dialog {dialog_kind, payload}` (**SDK**, not captured) |
| `hooks.SubagentStart`, `hooks.Stop` | options 2691–2939 | Registered in `initialize` as `hookCallbackIds`, then inbound `hook_callback {callback_id, input}` (**confirmed**). The Stop callback arrives before every normally ending `result` |
| `getSessionMessages` | worker; resume trimming 1438–1493; fork head | Reads `<config>/projects/<slug>/<id>.jsonl`; no CLI process is started (**confirmed**) |
| `forkSession(id, {upToMessageId, dir})` | runner 2431–2466, run in the history worker | Copies the transcript and remaps message UUIDs; no CLI process is started (**confirmed**) |
| `getSubagentMessages` | `subagentLaunchToolUseId`, `subagentModel` | Reads the subagent transcript (inferred) |
| `resolveSettings` | ClaudeCodeModelRoutes; mode availability | Merges user, project, local and managed settings (inferred) |

**How raw requests are sent.** `sendClaudeControlRequest` (1017–1036) uses `Reflect.get(query, "request")`. Its comment says SDK 0.3.316 types `mcp_call` and `list_permission_rules` but has no Query method for them. The SDK's own type file lists the same subtypes (`sdk.d.ts:5311`); see note 20, section 4.

### 2.4 Query options (`makeClaudeQueryOptions`, 2691–2939)
Each option is listed below with its CLI form, as read in the SDK and seen in captured command lines (note 20, section 3.1). "initialize" means the value is not on argv: it is a field of the `initialize` control request.

- **`model`**: the apiModelId. CLI: `--model=<id>`.
- **`title`**: initialize `title`.
- **`tools`**: `{type:"preset", preset:"claude_code"}` → `--tools=default`; an explicit list → `--tools=a,b`.
- **`permissionMode`**: always sent, as `--permission-mode=<mode>`. A launch-arg `--permission-mode` or `--dangerously-skip-permissions` decides the value; otherwise it comes from policy (section 5).
- **`includePartialMessages: true`**. CLI: `--include-partial-messages`.
- **`promptSuggestions`**: initialize `promptSuggestions`. **`effort`**: `--effort=<level>`.
- **`sessionId`**, or **`resume`** plus **`resumeSessionAt`**. CLI: `--session-id=`, `--resume=`, `--resume-session-at=`.
- **`allowedTools`**, **`disallowedTools`**: `--allowedTools=a,b`, `--disallowedTools=a,b`, omitted when empty.
- **`canUseTool`**: `--permission-prompt-tool=stdio`. **`allowDangerouslySkipPermissions`**: `--allow-dangerously-skip-permissions`.
- **`thinking`**: `{type:"adaptive", display:"summarized"}` plus `settings.showThinkingSummaries: true`. CLI: `--thinking=adaptive --thinking-display=summarized`. Not set when `alwaysThinkingEnabled` is false or the launch args say `--thinking-display omitted`.
- **`settings`**: may also carry `deniedMcpServers` and `precomputeCompactionEnabled` (see note 20). Merged from `--settings`, the model selection and `autoCompactWindow`. Its env block carries `ANTHROPIC_DEFAULT_<ALIAS>_MODEL`, `CLAUDE_CODE_AUTO_COMPACT_WINDOW` and `ENABLE_TOOL_SEARCH`. CLI: `--settings <json>`, the last argument.
- **`onUserDialog`**, **`onElicitation`**: callbacks, nothing on argv. **`supportedDialogKinds: ["resume_return"]`**: initialize.
- **`pathToClaudeCodeExecutable`**, **`env`**, **`mcpServers`** (section 6). The runner removes `mcpServers` before the SDK sees them and sends them with `mcp_set_servers`; left in, they would become `--mcp-config <json>`.
- **`systemPrompt`**: `{type:"preset", preset:"claude_code", append}`. The append text is initialize `appendSystemPrompt`. It is the runtime instructions, T3 orchestration, background-wait, send_to_user and device instructions, and the launch-arg append-system-prompt text. The launch text is folded in because the CLI overwrites `--append-system-prompt` with the initialize appendSystemPrompt.
- **`hooks`**: initialize `hooks`, as callback ids.
  - `SubagentStart` returns the device instructions as `additionalContext`.
  - `Stop` (`onStop`) returns `{continue:false}` while a /goal is active and T3 has a pending wake.
- **`plugins`**: `[{type:"local", path}]` from `--plugin-dir`. CLI: `--plugin-dir=<path>`.
- **`extraArgs`**: the remaining launch args (e.g. `thinking-display: summarized`). CLI: `--key value` each, after everything else.
- **`additionalDirectories`**: cwd, workspace extraRoots, attachmentsDir and `--add-dir`. CLI: one `--add-dir=<path>` each.
- **`cwd`**: the child's working directory.
- **`spawnClaudeCodeProcess`**: T3's own spawner (section 3.1).

---

## 3. Session lifecycle

### 3.1 Spawn
`spawnClaudeCodeProcess` calls `spawnClaudeProcessGroup` (529, watch script at 514):
- It runs `/bin/sh -c` with a group-watch script.
- fd 4 gates the exec until the pid is registered.
- EOF on fd 3 sends SIGTERM to the group, then SIGKILL after five seconds.
- The CLI is detached.
- stderr is kept as a 2048-byte tail.
- The group is SIGKILLed on exit.

Without a scope, one process-table poll serves all active CLIs (around 593–852 and 1668–1767). It follows each CLI's tree and any still-identical descendants already seen, even if reparented. A result lets the poll go idle after one last read; an offered prompt or assistant message resumes it. Close refreshes the tree before shutting stdin. On exit the runner takes another table, kills the surviving tree, then checks processes no older than the CLI for the exact `T3CODE_CLAUDE_CLI` environment entry, which finds jobs that left the tree unseen. A descendant leading its own group is killed as a group. Windows uses a SpawnWorker. Native binaries can run under the Linux agent-scope wrapper; scoped launches use systemd to stop leftover jobs instead.

### 3.2 Runner `openQuery` (1772–2385)
1. **Trim history, only for a resume turn** (`input.resume`, 1791–1812). `getSessionMessages` through the history worker, then `claudeResumeSessionAt` (1484–1493): drop trailing abort rows ("[Request interrupted by user]") and, if any were dropped, queued-command rows before them.
2. **Set env** (1813–1832):
   - `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` and `CLAUDE_CODE_RESUME_REASON=user_resume`, when `input.resume` and the history does not end on a failed request;
   - `T3CODE_THREAD_ID`;
   - `CLAUDE_CODE_TASK_LIST_ID` (the value already there, trimmed; the threadId when missing or blank).

   `MCP_CONNECTION_NONBLOCKING=0` on a resumed session and the subagent prompt-cache TTL are set by the adapter (`claudeQueryEnvironment`, 2542–2563). `T3CODE_CLAUDE_CLI` is added in the spawn hook. Note 20, section 3.3, has the whole environment.
3. **Start the CLI and connect MCP** (1942–2001). Call `query()`. If mcpServers is set, await `initializationResult()` (5 min boot timeout), report startup phase `"mcp"`, then `setMcpServers` (90 s timeout). Credentials travel over stdin, never argv.
4. **Retry on timeout** (2386–2430): once; a session that is not resumed retries under a new id. If `setMcpServers` times out twice and there are user servers, a third open keeps only T3's server and reports the others as unavailable.
5. **Classify errors** from the stream (2040–2106): root refusal of bypass (stderr), `"No conversation found with session ID:"` → `ClaudeConversationNotFoundError`, a nonzero or signalled exit → `ClaudeCodeStartupExitError`.
6. **Iterate the query directly** (`claudeQueryMessages`, 1185). The raw generator's `return()` deadlocks.
7. **Suppress the canUseTool "shadowed" warning** (`withoutClaudeCanUseToolShadowedWarning`).

### 3.3 Adapter `openQuery` (15545–16177)
Lines 15545–16177.
- **Continuation turns** keep the live process; a selection it can run live is applied (10 s limit, failure ignored and retried next turn).
- **Reuse** depends on the query-policy key, a transcript that has no messages the process never saw (`liveProcessMissedTranscriptMessages`, 15430; tail reads of 16 KiB, 2 MiB, 32 MiB), an updated program (only when the model changes too), the selection, and the `promptSuggestions` option. A process with background work or an owed wake is kept despite a stale transcript, a changed suggestion option or a changed folder list.
- **Live selection changes** (`applySelectionLiveUnlocked`, 15485): `setModel` only if the model id changed, then `applyFlagSettings` with `effortLevel`, `fastMode`, `ultracode` (`claudeLiveSelectionFlagSettings`, 2528). Allowed when the thinking setting is the same, effort is not being cleared and the pinned alias is the same (`canApplyClaudeSelectionLive`, 2517), and, for a model change, the opened permission mode matches. A refusal is logged and a new process takes its place.
- **After a denied ExitPlanMode**, `setPermissionMode` restores the mode the session was opened with (15733–15749).
- **Replacing a process while background work runs** fails with `ClaudeBackgroundWorkBlocksQueryReplacementError`.
- **On stream exit** it finalizes the active turn and ends subagents. A process that exits before init leaves no session; the prompt counts as dropped.

### 3.4 Turn start (`startTurn`, 16178–16748)
See "The plain path". The message is built from skill dispatch, images as base64 (gif, jpeg, png, webp), PDFs as document blocks within a page and byte budget, app context as `<external_key>` blocks and an effort prefix (3760, 16283–16336).

### 3.5 Interrupt, stop, restart (16750–16841)
See "The plain path" (16750–16841). `closeSession` is at 17029, `closeLiveQueryForNativeThread` at 17048.

### 3.6 Steer (16843–17028)
Lines 16843–17028. The runtime reports `reportsSteerAcceptance: true`.
- A steer that names a skill needs its own turn (`needsOwnTurn`, 6847).
- The steer has a uuid and `priority:"next"`, and `client_composed:true` when its text looks like `/name/…` (a path). App context is skipped only for a real slash command.
- The selection may be applied live. The steer goes into `pendingSteers` before it is offered.
- **After** the offer, `scheduleSteerBackgroundMoves` (11130–11230) asks `backgroundTasks(toolUseId)` for running foreground Bash, PowerShell and Task calls and root subagents: 3 s grace, then every second for up to 15 s while the CLI answers false, skipping a call whose assistant batch still has a later unresolved call. New tool uses reschedule it while steers are pending.
- `markSteersAccepted` (11232–11290) accepts a steer on `command_lifecycle` "started" or an echoed `user_message_uuid(s)`; cancelled, discarded or refused drops it.
- A successful result with steers still unread is held, and the next native turn answers them (14494–14516). Stop with an unread steer adds a "Steer delivery not confirmed" notice (11481–11522).

### 3.7 Rollback, fork, resume, other runtime methods
- **`rollbackThread`** (18228–18320): refuse with a turn active; close the live query; resolve the cursor to the turn's last root assistant uuid, mapped through a compacted copy (`resolveCopiedCursor`); undo auto-memory writes of the removed turns (`claudeAutoMemoryRollback.ts`); store the cursor in `nativeConversationHeadRef` for the next open's `resumeSessionAt`. Rolling back to thread start with no cursor allocates a new session id.
- **`forkThread`** (18321–18397): close the source query, `forkSession` with `upToMessageId` in the history worker, which also returns the copy's head uuid (the SDK remaps uuids); mark the new id as opened.
- **`resumeThread`** (17705–17787): see "The plain path".
- **`hasPendingBackgroundWork`** (`hasPendingBackgroundWorkForThread`, 17131): scheduled wakeups and cron jobs, held notifications, roster entries, running subagents, wake buffers. `backgroundTasksEndWithProcess: true`.
- **mcpApps** (17807–17885): `listTools`, `callTool` (refused if a deny rule may cover the tool, because `mcp_call` skips permission checks), `readResource`.
- **mcpSignIn** (17931–18002): start (`mcp_authenticate`), complete (`mcp_oauth_callback_url`), reconnect.
- **Stopping work:** `stopTask` (18003), `awaitBackgroundTasks` (18047), `stopSubagent` (18107; calls stopTask, then waits 2 s for the native outcome).
- **`readThreadSnapshot`** is unsupported.
- **`compactThread`** sends "/compact". `prepareCompaction` / `applyPreparedCompaction` (17373, 17496) are background compaction (note 20).

### 3.8 Capabilities (Support 51–149)

| Capability | Value |
|---|---|
| Multiple threads per session | no |
| Model switch | yes |
| Rollback, fork | yes |
| Steering, queued input | yes |
| Interrupt | yes |
| Approvals | command, file-read, file-change |
| Plan, todo, proposed plan, questions | yes |
| Subagents | yes |
| runtimePolicy | native |

---

## 4. Event mapping

### 4.1 Emitted events
The provider-core events (`packages/provider-core/src/server/ProviderAdapter.ts`) are: `app_thread.created`, `provider_session.updated`, `provider_thread.updated`, `thread_model_selection.updated`, `provider_turn.updated`, `node.updated`, `subagent.updated`, `message.updated`, `turn_item.updated`, `steer.updated`, `background_work.updated`, `background_work.lost`, `command_output.delta`, `prompt_suggestion.updated`, `runtime_request.updated`, `plan.updated`, `turn.terminal`.

### 4.2 Echo gate (`handleSdkMessage`, 14647–14796)
- `promptEchoMode` is per process: `unknown`, `acknowledged`, `early`, `result_only`.
- Gated frames are root `assistant`, `user`, `stream_event` and every `result`. In `early` mode they are held until the prompt uuid is echoed; in the other modes they pass.
- The first echo makes the mode `early` if it is not on a result and nothing gated came before it, else `result_only`.
- Held frames are released for AskUserQuestion or an approval inside `canUseTool`.
- A `result` for another turn is dropped, or in `early` mode buffered with the held frames as a wake.
- `command_lifecycle` "completed" without "started" for this prompt fails the turn ("acknowledged but never started").

### 4.3 Frame handler (`handleSdkMessageFrame`, 12646–14538)

**Turn-independent frames**

| Frame | Mapping |
|---|---|
| `prompt_suggestion` | `prompt_suggestion.updated` (12657–12681; only for the latest completed turn with no turn active; `packages/provider-core/src/server/promptSuggestion.ts`) |
| `rate_limit_event` | `onUsageLimits`. A rejected status without overage also gives a system_notice "usage limit… paused until" |
| any frame with no active turn | wake buffering and roster updates |

**Turn start and status**

| Frame | Mapping |
|---|---|
| `system/status requesting`, or `command_lifecycle` started | clears the startup phase (`resume` or `launch`; the root's first `stream_event` also does) and arms an unanswered-request watchdog (`PROVIDER_RETRY_BUDGET_MS`) |
| `system/ui_panes` with `focus_requested_id` | fail the turn and close |

**Synthetic and hook text**

| Frame | Mapping |
|---|---|
| synthetic user "Stop hook feedback:\n" | notification item |
| `<synthetic>` assistant text "Goal set: ", "Goal active: ", "Goal cleared after an unrecoverable error (" | /goal tracking |

**Streaming text and thinking**

| Frame | Mapping |
|---|---|
| `stream_event` message_start, message_delta, content_block_start/delta/stop (thinking, text) | coalesced deltas (`ProviderTextDeltaCoalescer.ts`). Item ids are `${msgId}:text:N` and `${msgId}:thinking:N`. Usage is taken from message_start and message_delta (merge semantics). message_stop marks a possibly abandoned attempt |
| `assistant` snapshot | reconciled with the streamed text. On Claude 5.1+, the second thinking block before a tool_use is published as text (`claudeWritesUpdatesAsThinking`) |
| assistant `error: "rate_limit"` (`api_error_params.rate_limit_info`), `"authentication_failed"` | usage-limit and auth handling |

**Compaction and context**

| Frame | Mapping |
|---|---|
| `system/status` with compact_result, or status null | compaction item status |
| `conversation_reset` | usage reset to 0, app context forgotten |
| `compact_boundary`, `status: compacting` | compaction item with pre/post tokens; usage only when `post_tokens` is present |

**Notices and retries**

| Frame | Mapping |
|---|---|
| `system/model_refusal_fallback`, `system/informational` (non-info) | system_notice. "Stop says: " notices are skipped. A fallback that is not local, or an informational notice with `model_restriction`, also emits `thread_model_selection.updated` and forces the next turn to reapply the selection |
| `system/api_retry` | retry item plus an expiry watch. 429 → usage_limit; null status → transport_error |

**Subagents and background work**

| Frame | Mapping |
|---|---|
| subagent frame whose `parent_tool_use_id` is unknown | buffered (cap 64 tool uses / 256 frames) |
| `system/background_tasks_changed` | roster → `background_work.updated` (local_bash → command; Monitor-started → monitor) |
| `system/task_started`, foreground local_bash | tails `<tmp>/claude-<uid>/<project>/<session>/tasks/<task>.output` into `command_output.delta` (`ClaudeTaskOutputTail.ts`) |
| `system/task_started`, otherwise | subagent node (`node.updated`, `subagent.updated`): workflow type, forked skill `forked-command-<name>`, nested depth |
| `system/task_progress`, `system/task_notification` | subagent progress and outcome, plus wake reports |
| `system/session_title_changed` with a rename result | `app_thread.created` title |

**Tool calls**

| Frame | Mapping |
|---|---|
| `tool_use` Agent | pending subagent launch |
| `tool_use` TodoWrite | todo_list → `plan.updated` |
| `tool_use` other | tool call start (already from `stream_event content_block_start`; the snapshot adds input and presentation from `tool_use_meta`) |
| `tool_result` (user frames, plus assistant server-tool results) | settle the call using structured `tool_use_result` and `tool_result_meta.non_execution_kind`. Includes MCP app capture |
| TaskCreate / TaskUpdate / TaskList results | update the todo list from `<config>/tasks/<listId>/N.json` |
| subagent assistant text and thinking | child-thread messages |

**Result**

`result` (14338–14536): MCP startup report and usage re-emit, then steer continuation (`terminal_reason` aborted_streaming or aborted_tools), usage-limit classification and `providerFailureFromResult`, a held result for unread steers, `finalizeActiveTurn` → `turn.terminal`.

Other system frames seen in fixtures: `thinking_tokens`, `hook_started`, `hook_response`, `task_updated`, `commands_changed`. Their handling is not separately noted here.

### 4.4 Tool classification
Lines 4299–4339; names are lowercased with spaces, `_` and `-` removed.

| Tool | Becomes |
|---|---|
| bash, powershell | command_execution (exit code parsed from a leading "Exit code N") |
| edit, multiedit, notebookedit, write | file_change (`operation` edit or create) |
| read, glob, grep, ls | dynamic_tool, request kind file-read |
| webfetch, websearch | web_search |
| agent, task, todowrite, toolsearch, monitor, sendmessage, taskstop | dynamic_tool command |
| unknown | dynamic_tool command |

A running call with empty input shows `""` (command) or `"file"`.

### 4.5 Wake buffering (`bufferWakeMessage` 11936, `offerWakeContinuation` 12168; note 08)
Frames that arrive with no active turn are buffered per native thread in `wakeBuffers`.

**What counts as wake evidence:**
- a pending task or subagent notification;
- a nested subagent notification;
- a known or new subagent `task_started`;
- a turn-start message;
- `assistant`, `user`, `result` or `rate_limit_event` frames.

**The `requestedContinuations` latch** has `retired` = `null`, `"unopened"` or `"opened"`.
- An empty task-notification success result (`num_turns 0`, `isClaudeEmptyTaskNotificationSuccess`) sets the latch to "unopened".
- A real `result` releases the latch and calls `offerBufferedWake`.

**Wake reports** come from `recordWakeReport` (opaque task, or subagent with label, outcome and childThreadId).

**When a continuation is offered.** A continuation opens only after a root init, user, assistant or result frame proves a wake began, because background child frames can stream while the root is idle.

**`offerWakeContinuation`:**
- needs `lastTurnRouteByNativeThread`; otherwise it logs `claude-wake-turn-unroutable`;
- sets a token-guarded latch;
- builds `backgroundWorkNotification` from the reports (a Monitor event when there are no reports);
- offers `{threadId, providerThreadId, driver, detail, notification, clearIfCurrent, onRunEndedWithoutStarting}` to `continuationRequests`.

`retireOfferedWake` drops what an unstarted continuation would have shown, but keeps the starts of subagents still running.

---

## 5. Permissions

### 5.1 Mode mapping (`permissionModeForClaudeRuntimePolicy`, 4029–4075)
- **interactionMode `plan`** → `plan`.
- **approvalPolicy `never`:**
  - readOnly → `dontAsk`;
  - dangerFullAccess or externalSandbox → `bypassPermissions`;
  - otherwise by runtimeMode: approval-required → `dontAsk`, auto-accept-edits → `acceptEdits`, else `bypassPermissions`.
- **Any other explicit approvalPolicy** → `default`.
- **Sandbox:** readOnly → `dontAsk`; dangerFullAccess → `default` if approval-required, else `bypassPermissions`.
- **runtimeMode:** approval-required → `default`, auto-accept-edits → `acceptEdits`, auto → `auto`, full-access → `bypassPermissions`.

### 5.2 Query policy (`claudeRuntimeQueryPolicyForRuntimePolicy`, 4091–4143)
- Bypass is downgraded to `auto` (or `default`) when settings disable it, via `resolveClaudeModeAvailability`. That function (`ClaudeModeAvailability.ts`) reads `remote-settings.json` plus SDK `resolveSettings`; if it fails, bypass counts as disabled (6936–6960).
- readOnly limits tools to Read, Glob and Grep.
- `installPermissionCallback` is true when downgraded, in `auto`, in plan mode, or when approvals are on (approvalPolicy other than `never`, or runtimeMode approval-required or auto-accept-edits). The callback is passed in every mode; an approval card is shown when this flag is set **or** the mode is `bypassPermissions` (`requiresClaudeApproval`, 4239).
- A launch-arg `--permission-mode` or `--dangerously-skip-permissions` overrides all of this.

### 5.3 `canUseTool` (14798–15062)
The checks run in this order:
1. No active turn → deny.
2. `Agent` → remember the subagent launch.
3. Otherwise, make sure the tool call has started.
4. `AskUserQuestion` → a user_input runtime request. The answer is `updatedInput: {questions, answers: {q: "a, b"}}`.
5. `ExitPlanMode` → emit a proposed_plan projection, then deny with "The client captured your proposed plan…".
6. Plan mode with approvalPolicy never → deny.
7. Approval not required → allow.
8. Bash under bypass with no matched ask rule and a removal safety reason ("Dangerous rm…", "dangerous removal", or one of two `shell -c` script messages, 14969–14984) → deny with an explanation. The match is on text, because the SDK drops `decision_reason_type` and the dangerousRemoval discriminator.
9. Otherwise, an approval request:
   - prompt = command, title, description, decisionReason or a summary;
   - presentation adds `fullAccessOverride` (provider_check or ask_rule);
   - under `suppressAlwaysAllowRule`, only Decline / Approve are offered.

An abort signal resolves the request as cancel.

### 5.4 Reply (`permissionResultFromDecision`, 5164–5227)

| Decision | Result |
|---|---|
| accept | `{behavior:"allow", updatedInput, toolUseID, decisionClassification:"user_temporary"}` |
| acceptForSession | `"user_permanent"` plus `updatedPermissions` (see below) |
| decline / cancel | `{behavior:"deny", message, toolUseID, decisionClassification:"user_reject", interrupt: true if cancel}`. message: "The user declined this tool call and said:\n<feedback>" with feedback, else "User cancelled tool execution." or "User declined tool execution." |

For acceptForSession, `updatedPermissions` is built from the suggestions:
- destination is set to `"session"`;
- `setMode` entries are dropped under a managed ceiling;
- when there are no suggestions, a default `addRules` for the tool is used.

### 5.5 Elicitation and user dialog
- **`onElicitation` (15067–15230).** An MCP elicitation becomes an approval card: Cancel / Decline / Always allow this session / Approve. Accept fills the form from the schema, with defaults stripped. T3's own server requests go through `mcpSessions.findApprovalRequest` and `answerApprovalRequests`; their card has no "Always allow this session" and shows the kept request's `pushHooks` instead of an app name. A form with no one-time approval answer (URL mode, a form asking for a value) and a request outside a turn are answered cancel with no card. "Always allow this session" is offered only when `mcpElicitationOffersSessionApproval({mode, requestedSchema})` says so, and grants the server and message pair (`mcpElicitationSessionGrants`), and a repeat is accepted with no card. When the SDK aborts a pending card, it is cancelled as node, turn item, then runtime request. It never returns null. talia checks the acceptance under Node and replays upstream's 7 tests of `describe("MCP elicitations")` as unit tapes.
- **`onUserDialog` (15232–15320).** Only `resume_return` is handled. If idle compaction is "off", it continues. Otherwise it asks an AskUserQuestion with compact / keep / never answers.

---

## 6. MCP injection (`claudeMcpQueryOverrides`, 3016–3118)
- **T3's server:** `mcpServers["t3-code"] = {type:"http", url: <session endpoint>, headers:{Authorization}, timeout: 65 min}`.
- **User servers:** stdio, or http with OAuth clientId/secret.
- **allowedTools** gets `mcp__t3-code__*`. Under a readOnly sandbox it gets a read-only list instead (around 2984–3005).
- **Disabled skills** go into `settings.skillOverrides` as "off".
- **Delivery** is `setMcpServers` after init, not argv. `MCP_CONNECTION_NONBLOCKING=0` is set on resume.
- There is no in-process SDK MCP server.
- **Startup failures** are reported to the MCP session registry (`reportStartup`, from init and at each result), not as transcript notices.
- **Probe:** `mcpServers:{}`, `strictMcpConfig`, `ENABLE_CLAUDEAI_MCP_SERVERS=false`, `CLAUDE_CODE_AUTO_CONNECT_IDE=0`.

---

## 7. Usage, quota, errors, auth, versions

### Usage
- Comes from stream `message_start` / `message_delta` and result usage. There is no context breakdown any more.
- Advisor iterations double-count.

### Usage limits
- Window labels: `five_hour`, `seven_day`, `seven_day_opus`, `seven_day_sonnet`, `seven_day_overage_included`, `overage`.
- Implementation in `apps/server/src/provider/claudeUsageLimits.ts` (not read).
- In a turn, a rejected `rate_limit_event` without overage shows one notice per type and reset time (12696–12781). At the result (14447–14484): `model` and `seven_day_*` limits give a model reset (with `windowId` for opus and sonnet), the others an account reset; the reset is unknown if any limit's is; the model reset wins only if later. `turn.terminal` carries `modelCooldown {resetAt, windowId, accountResetAt}`.

### Turn status (`terminalStatusFromResult`, 5372)
- `aborted_*` → interrupted.
- Success with `api_error_status` 529 or 429, a known terminal_reason, or `is_error` with a hint → failed.
- Error subtypes: "interrupt" → interrupted, "cancel" → cancelled.

### Terminal result errors (`terminalResultError`, 5335)
`api_error`, `malformed_tool_use_exhausted`, `budget_exhausted`, `structured_output_retry_exhausted`, `tool_deferred_unavailable`, `turn_setup_failed`, `blocking_limit`, `rapid_refill_breaker`, `prompt_too_long`, `image_error`, `model_error`.

### Provider failures (`providerFailureFromResult`, 5579)
- 429 → usage_limit.
- Gateway 503/429 "reset after Xh Ym Zs" regex (429 also accepts "retry after").
- CLIProxyAPI "All credentials… cooling down" regex.
- `[ede_diagnostic]` errors are filtered.
- `claudeRewrittenVersion` detects a proxy rewriting the CLI version ("API Error: 400 Claude Code X does not support this model; version Y").

### Auth
- From the initialize `account` (email, subscriptionType, tokenSource, apiKeySource, apiProvider).
- Assistant `error: "authentication_failed"` is also handled.
- Settings sign-in (`apps/server/src/provider/ClaudeAuth.ts:29–387`) owns a separate `claude auth login --<method>` process, not an SDK query. `callbackMode: "server"` captures the URL opened through `BROWSER`, falling back after 1 s to the URL the CLI prints; other clients get the URL printed with `BROWSER=true` and paste a one-time code through `provider.auth.complete`. A code is accepted unless the browser was given a loopback redirect. Claude does not take a `provider.auth.respond` interaction or support removing an individual method. Login success requires `claude auth status --json` to exit zero and report `loggedIn: true`.
- The shared controller (`packages/provider-core/src/server/providerAuthFlow.ts:260–560`) scopes the URL, interaction, expiry and flow id to the authenticated session that started the flow. `apps/server/src/provider/ProviderAuthService.ts:81–198,226–307` serializes credential changes, releases sessions by provider binding rather than current model selection, and invalidates other instances sharing those credentials. Claude binds by canonical config directory (`apps/server/src/provider/Drivers/ClaudeHome.ts:154–167`, `ClaudeDriver.ts:456–465`).

### Versions
- `claude --version`.
- Per-model `compatibility.minVersion` in `apps/server/src/provider/model-manifest.json` (2.1.111, 2.1.154, 2.1.169, 2.1.219, 2.1.257, 2.1.280, 2.1.284, 2.1.293, 2.1.321), enforced by `ClaudeModelCatalog`.
- `CLAUDE_RESUME_RESTORES_MODEL_LEDGER_VERSION = "2.1.280"` (5554).

---

## 8. Structural map of CAV2
| Lines | Contents |
|---|---|
| 1–473 | imports, usage helpers, deadlines (475–510) |
| 514–852 | process-group spawn, descendant tracking |
| 853–1186 | tool lists, raw control requests (1017–1036), MCP app helpers, `claudeQueryMessages` (1185) |
| 1190–1634 | protocol logging, history and resume trimming, worker, warning suppression |
| 1635–2515 | query runner: openQuery 1772–2385, open with retries 2386, fork 2431 |
| 2517–2690 | live selection, env, tool-search, sleep-timer parsing |
| 2691–3118 | query options, launch args, MCP overrides |
| 3120–3478 | goal, thread and cursor helpers |
| 3478–3955 | user message and attachments |
| 3956–4433 | tool types, permission policy, tool classification |
| 4427–5128 | background tasks, tool output parsing, subagent result text |
| 5125–5320 | approvals and elicitation |
| 5322–5690 | result and failure classification |
| 5686–5820 | artifacts, usage limits |
| 5823–6517 | state interfaces, subagent launch, questions, todos, task list |
| 6554–18415 | `makeClaudeAdapter` (breakdown below) |
| 18417–18472 | driver create |

Inside `makeClaudeAdapter`, `openSession` starts at 6859:

| Lines | Contents |
|---|---|
| 6876–7555 | state |
| 7555–12645 | helpers: startup phase, usage, watchdogs, roster and wake state, subagent nodes, workflow members, tool-call artifacts (8596), transcript followers, approval artifacts, steers, `finalizeActiveTurn` (11291), wake buffering |
| 12646–14538 | frame handler |
| 14540–14796 | routing and echo gate |
| 14798–15320 | callbacks |
| 15545–16177 | openQuery |
| 16178 | startTurn |
| 16750 | interrupt |
| 16843 | steer |
| 17029–17670 | close, transcript state, background compaction |
| 17672–18398 | runtime methods |

---

## 9. Fixture format and translation feasibility

### 9.1 Format
Transcripts live at `apps/server/testkit/fixtures/<scenario>/claude_transcript.ndjson`. The types are in `apps/server/testkit/ProviderReplayFixtures.ts`. Each file is ndjson with four record types:

- **`transcript_start`**: `{provider, protocol: "claude-agent-sdk.query", version, scenario, metadata: {prompts, model, nativeSessionId, queryMode, tools, permissionMode}}`.
- **`expect_outbound`**: `{label, frame}`. Frame types:
  - `query.open`, `prompt.offer`, `query.interrupt`;
  - `query.set_model`, `query.apply_flag_settings`, `query.set_permission_mode`;
  - `query.stop_task`, `query.background_tasks`;
  - `session.fork`, `subagent.lookup`;
  - `permission.response`.
- **`emit_inbound`**: `{label, frame, afterMs?}`. Carries raw SDK messages (`stream_event`, `assistant`, `user`, `result`, `system/*`, `rate_limit_event`, `command_lifecycle`) plus the pseudo-frames `permission.request`, `session.forked` and `subagent.found`.
- **`runtime_exit`**: `{status}`.

Recorded versions are SDK 0.2.111 and 0.3.276. The CLI versions, from the recorded `system/init` frames, run from 2.1.111 (15 of the 37 recordings) to 2.1.326. Old fixtures lack prompt uuids and `command_lifecycle`.

### 9.2 Frame census across all 42 Claude transcripts

| Frame | Count |
|---|---|
| stream_event | 1330 |
| system/thinking_tokens | 271 |
| assistant | 214 |
| init | 87 |
| result success | 85 |
| prompt.offer | 76 |
| status | 73 |
| user | 66 |
| query.open | 55 |
| runtime_exit | 55 |
| command_lifecycle | 41 |
| background_tasks_changed | 39 |
| hook_started | 33 |
| hook_response | 33 |
| rate_limit_event | 33 |
| task_started | 29 |
| task_notification | 29 |
| task_updated | 20 |
| task_progress | 18 |
| api_retry | 10 |
| session.fork | 5 |
| session.forked | 5 |
| commands_changed | 4 |
| permission.request | 4 |
| permission.response | 4 |
| query.interrupt | 4 |
| compact_boundary | 2 |
| subagent.lookup | 1 |
| subagent.found | 1 |
| error_during_execution | 1 |

### 9.3 Matching rules (`apps/server/src/orchestration-v2/Adapters/ClaudeAdapter.testkit.ts` 280–993)
- `makeReplayQueryRunner` keeps a cursor through the transcript.
- Outbound frames are compared by `sameFrame`: stable key-sorted JSON, after normalising "Context handoff (" summary text to `<dynamic-summary>`.
- **`prompt.offer`:** the uuid is removed from the comparison, but an actual uuid is required when the expected frame has one. Recorded→actual uuid replacements are then applied to inbound `user_message_uuid(s)` and `command_uuid`.
- **`query.open`** compares only a stable subset:
  - compared: model, tools, permissionMode, allowedTools, disallowedTools, settings, allowDangerouslySkipPermissions, resumeSessionAt, forkSession, and sessionId or resume;
  - not compared: cwd, env, mcpServers, systemPrompt, hooks, callbacks.
- **`permission.request`** invokes `canUseTool` with options: suggestions, blockedPath, decisionReason, title, displayName, description, toolUseID, agentID, and `requestId = toolUseID`. The next `permission.response` must match the result exactly.
- **Stubs:**
  - `renameSession` → void;
  - `mcpServerStatus` → [];
  - `autoCompactThreshold` and `claimBackgroundCompaction` are absent;
  - MCP methods die;
  - `close` → void;
  - `subagentModel` → null;
  - `allocateSessionId` = metadata `nativeSessionId`;
  - resumed session ids get a one-line transcript file written first (around 1053), because `resumeThread` looks for one.

### 9.4 Feasibility
**Recommended approach.** The Rust driver should expose the same seam: a query-session trait with exactly the operations in section 2.3. Replay then becomes a fake implementation that consumes the ndjson as-is. This is how T3's own replay works, and it needs no stream-json translation. Its cost is that the real transport is never exercised by fixtures.

**Translating to real CLI frames is feasible.** The mapping would be:

| Pseudo-frame | CLI form |
|---|---|
| `query.open` | argv + initialize |
| `prompt.offer` | user line |
| `permission.request` | inbound `can_use_tool` |
| `permission.response` | control_response |
| `query.*` | control_requests |
| `session.fork`, `subagent.lookup` | no CLI equivalent (file operations) |

This mapping has been checked against captures of a real CLI; note 20, section 7, gives it entry by entry, with the wire traffic that never appears in a recording (the Stop hook callback in every turn, control responses, `session_state_changed`).

The echo gate's `unknown` and `result_only` modes must be kept for the old fixtures.

---

## 10. Traps

1. **Iterate the Query directly.** The raw generator's `return()` deadlocks (1185).
2. **The SDK has no deadline on control requests, and the CLI waits about 30 s per MCP server.** T3 adds its own timeouts: 5 min init, 90 s setMcpServers, 10 s interrupt, 10 s exit wait, 10 s live selection before a wake, 15 s auto-compact threshold, 2 s stopSubagent outcome.
3. **Some replayed frames are not prompt echoes.** The setModel reply is a replayed `<local-command-stdout>` user frame, and a `/compact` echo is not a reply either.
4. **Claude 5.1+ writes pre-tool prose as thinking.**
5. **Results can belong to other turns (wakes).** Empty task-notification results have `num_turns 0`.
6. **The CLI holds a steer behind a running foreground tool, and "now" priority cancels tools.** T3 uses "next", offers the steer, and then calls `backgroundTasks` (section 3.6).
7. **A fresh session id may already have a transcript**, hence the retry with a new id. `--resume` exits when the session store is missing.
8. **initialize's appendSystemPrompt overwrites `--append-system-prompt`**, so launch text must be folded into the append.
9. **The SDK drops `decision_reason_type` and the dangerousRemoval discriminator**, so "Dangerous rm" is matched by text. The canUseTool "shadowed" warning is suppressed.
10. **The task list is keyed by session unless `CLAUDE_CODE_TASK_LIST_ID` is set.**
11. **The macOS CLI ignores TMPDIR** for task output paths.
12. **The transcript is flushed every 100 ms**, so transcript reads can lag.
13. **Root refusal of bypass appears only on stderr.**
14. **`mcp_call` skips permission checks**, so T3 pre-checks deny rules.
15. **Frames from the `<synthetic>` model carry /goal and failure state.**
16. **message_delta usage has merge semantics, and advisor iterations double-count.**
17. **Stop kills the process** (interrupt, then close).
18. **If the process exits before init, `claudeQueryLeftNoSession` applies.**
19. **The SDK reads `process.env`**, so a different config dir needs a separate worker process.
20. **`forkSession` remaps UUIDs**, so the head must be re-read after a fork.

---

## 11. What a Rust Claude driver needs

Components in build order, with rough Rust line counts:

1. **Stream-json transport (~1.2k).** Process-group spawn with the kill-on-EOF watchdog and launch gate, line codec, control-request multiplexer with per-request timeouts, inbound callback dispatch (`can_use_tool`, hooks, elicitation, user dialog), stderr tail, descendant reaping.
2. **Option → argv and initialize builder (~600).** Settings and env merging, systemPrompt append, hooks, plugins, MCP servers through `mcp_set_servers` after init.
3. **Transcript store (~700).** Read session jsonl, resume trimming, fork with UUID remap, subagent lookup, settings resolution and remote-settings, task-list JSON, task-output tail.
4. **Query-session trait plus fixture replay fake (~800).** Unlocks the 42 transcripts early.
5. **Turn core (~2.5k).** Echo gate, stream coalescing, assistant reconciliation, result classification and failure taxonomy, usage and limits.
6. **Tools and permissions (~1.5k).** Tool classification, permissions, AskUserQuestion, ExitPlanMode, elicitation.
7. **Subagents and background work (~3k, the hardest part).** Subagent trees, background roster, wake buffering and the continuation latch.
8. **Remaining operations (~1.5k).** Steer, rollback, fork, interrupt, live model apply, MCP apps and sign-in.

Total: roughly 11–12k lines of Rust.

Biggest risks:
- ~~the wire names are inferred~~ closed by note 20: the names are confirmed from the SDK source and captures;
- wake and continuation semantics live partly in code this pass did not read (see note 08);
- CLI version drift: fixtures are 2.1.111, while the manifest requires ≥ 2.1.280 for some models;
- replay at the SDK seam never exercises the real transport.

---

## 12. Open questions
- ~~What are the exact stream-json subtypes and payloads for initialize, set_model, apply_flag_settings, background_tasks, mcp_set_servers, mcp_read_resource, the user dialog, and the usage/getSettings calls?~~ Answered in note 20, section 4. Still open there: the `request_user_dialog` exchange and a successful `mcp_read_resource` were not captured.
- Can `forkSession` be done through CLI flags, or must the UUID remapping be reimplemented? The CLI has `--fork-session`, but upstream does not use it: it forks the transcript file and resumes the copy (note 20, section 6.9). Matching upstream means reimplementing the file operation.
- Is replay at the SDK seam acceptable as the verifier, or must fixtures be converted to wire frames?
- Roster and wake state, transcript followers and MCP app capture: see note 08, which read them.

---

## 13. What was read

Line numbers and file names in this section are 5c94125b's. For the correction, the diff of `ClaudeAdapter.ts` since then was read whole, and the plain-path ranges above were read at the pin.

### Read fully
- `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts`: lines 1–7000, 10770–11300, 11560–11760 and 12175–17167.
- `apps/server/src/orchestration-v2/Adapters/ClaudeTaskOutputTail.ts`
- `apps/server/src/orchestration-v2/Adapters/promptSuggestion.ts`
- `apps/server/src/claudeHistoryWorker.ts`
- `apps/server/src/claude-history-worker.ts`
- `apps/server/src/orchestration-v2/testkit/ProviderReplayFixtures.ts`
- `apps/server/src/orchestration-v2/testkit/ClaudeReplayFixtures.integration.test.ts`
- `apps/server/src/provider/ClaudeCodeModelRoutes.ts`
- `docs/internals/03_providers.md`
- `docs/user/providers-claude.md`
- `docs/internals/01_architecture.md`
- Fixtures `simple` and `turn_interrupt`.

### Read partially
- `ClaudeAdapterV2.ts` 7000–10770 and the rest of 11300–12175: function-name map only.
- `apps/server/src/provider/ClaudeProvider.ts`: 1–80, 259–296, 440–965.
- `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.testkit.ts`: 1–140, 280–1000.
- `apps/server/src/orchestration-v2/Adapters/ProviderTextDeltaCoalescer.ts`: first 60 lines.
- `packages/provider-core/src/server/ProviderAdapter.ts`: grep of types and the event list.
- Fixtures `subagent` and `message_steering`: all but the stream_event frames.
- Permission frames from `tool_call_denied_write` and `claude_auto_mode_unavailable`.
- Frame-type census over all 42 Claude transcripts.
- Recorder script: imports only.
- `apps/server/src/provider/ClaudeModelCatalog.ts`: grep only.

### Not read
- `apps/server/src/orchestration-v2/Adapters/claudeWorkflowProgress.ts`
- `apps/server/src/provider/ClaudeTurnTokenUsage.ts`
- `apps/server/src/provider/claudeUsageLimits.ts`
- `apps/server/src/provider/Drivers/ClaudeHome.ts`
- `apps/server/src/provider/Drivers/ClaudeSkills.ts`
- `apps/server/src/provider/Drivers/ClaudeSkillDispatch.ts`
- `apps/server/src/provider/Drivers/ClaudeExecutable.ts`
- `apps/server/src/provider/Drivers/ClaudeDriver.ts`
- `apps/server/src/orchestration-v2/testkit/ProviderReplayHarness.ts`
- `apps/server/src/claudeModelOptions.ts`
- `apps/server/src/orchestration-v2/ClaudeAutomaticDelivery.integration.test.ts`
- The rest of the testkit.
- The SDK source itself. It is in the checkout under `node_modules/.pnpm`; note 20 read it.
