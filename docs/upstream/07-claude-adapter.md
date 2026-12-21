> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 22/77 (28%) of cited lines unchanged, 22% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Claude adapter: SDK surface, session lifecycle, event mapping, permissions, replay fixtures
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts` lines 1–7000, 10770–11300, 11560–11760 and 12175–17167, with 7000–10770 and the rest of 11300–12175 known only from a function-name map. Also the supporting files listed in "What was read".
- Pass: first pass (lines 6564–12182 of ClaudeAdapterV2.ts were later read line by line; see note 08)

All paths below are relative to the upstream repo root. "CAV2" means `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts` (17,167 lines). Bare line numbers refer to CAV2.

How to read the markings: this note was written without reading the SDK, and its first version said the SDK source was not in the checkout. That was wrong: once dependencies are installed it is under `node_modules/.pnpm/@anthropic-ai+claude-agent-sdk@0.3.321_*/`, with a documented type file. [Note 20](20-claude-cli-wire.md) read it and captured real CLI traffic. The wire names in sections 2.3 and 2.4 have been corrected from that note and are marked **confirmed** (read in the SDK and seen in a capture) or **SDK** (read in the SDK only). Statements still marked "inferred" elsewhere in this note were concluded from usage and not read in code. For anything about the wire, note 20 is the reference.

---

## 1. Summary

- **Two kinds of SDK use.** T3 uses `@anthropic-ai/claude-agent-sdk` ^0.3.321 (`apps/server/package.json:37`) for two things:
  - a live `query()` session that talks to the `claude` CLI over stream-json;
  - four transcript-file utilities (`getSessionMessages`, `forkSession`, `getSubagentMessages`, `resolveSettings`) that never talk to the CLI process (inferred from usage).
- **Fixtures sit at the SDK level, not the wire level.** They are recorded against a fake `ClaudeAgentSdkQueryRunner` service (1070–1110). About 90% of inbound frames are raw CLI stdout messages that pass through unchanged. Outbound frames are pseudo-frames (`query.open`, `prompt.offer`, `permission.response`, …). The real runner (`layerQueryRunner`, 1756–2576) is never exercised by replay.
- **Most of the code is semantics, not transport.** Transport and launch account for roughly 2.5k lines. The other ~14k cover:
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

### 2.1 Imports (CAV2:43–75)
- **Functions:** `query`, `forkSession`, `getSessionMessages`, `getSubagentMessages`, `resolveSettings`.
- **Types:** `CanUseTool`, `ElicitationRequest`, `ElicitationResult`, `EffortLevel`, `ForkSessionOptions`, `ForkSessionResult`, `HookCallback`, `McpServerStatus`, `Options`, `PermissionMode`, `PermissionResult`, `PermissionUpdate`, `Query`, `Settings`, `SpawnOptions`, `SpawnedProcess`, `SDKAssistantMessage`, `SDKControlGetContextUsageResponse`, `SDKAPIRetryMessage`, `SDKMessage`, `SDKRateLimitInfo`, `SDKResultMessage`, `SDKUserMessage`.
- **From `sdk-tools`:** `AskUserQuestionInput`, `WebSearchOutput`.

### 2.2 Other SDK users
- **`apps/server/src/provider/ClaudeProvider.ts` (capability probe).**
  - Calls `query`, then `initializationResult()`, `usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET({skipBehaviors:true})` and an undeclared `getSettings`.
  - Probe options (259–296): `persistSession:false`, `settings:{disableAllHooks:true}`, `allowedTools:[]`, `mcpServers:{}`, `strictMcpConfig`, env `ENABLE_CLAUDEAI_MCP_SERVERS=false` and `CLAUDE_CODE_AUTO_CONNECT_IDE=0`. It also sets `settingSources`, `abortController`, `stderr` and `executableArgs`.
  - The prompt is an async generator that never yields.
  - It reads `init.account` (email, subscriptionType, tokenSource, apiKeySource, apiProvider), `init.commands` and `init.models`.
  - The version comes from `claude --version` via spawnAndCollect. Auth status comes from the init account.
- **`apps/server/src/provider/ClaudeCodeModelRoutes.ts`** uses `resolveSettings`.
- **Type-only imports** appear in `ClaudeModelCatalog.ts`, `claudeUsageLimits.ts` and `ClaudeTurnTokenUsage.ts` (all in `apps/server/src/provider/`).
- **`apps/server/src/claudeHistoryWorker.ts` and `apps/server/src/claude-history-worker.ts`** run `forkSession` and `getSessionMessages` in a separate Node process (`__claude-history` or the worker .mjs, with `ELECTRON_RUN_AS_NODE=1`). This is needed when `CLAUDE_CONFIG_DIR` differs from the host's, because the SDK reads `process.env`.

### 2.3 Query session interface
The interface is `ClaudeAgentSdkQuerySession` (910–966), implemented in the runner at 2130–2440.

| SDK item | Where | CLI stream-json equivalent |
|---|---|---|
| `query({prompt: AsyncIterable<SDKUserMessage>, options})` | runner `openQuery` 1894–2140; probe | Spawn `claude` with stream-json in and out, then write an `initialize` control_request (**confirmed**) |
| `messages` stream | 910–966 | stdout lines, minus control messages and the `system/session_state_changed` frames marked `sdk_host_only`, which the SDK keeps to itself (**confirmed**; every such frame in the captures has the mark) |
| `offer(SDKUserMessage)` → pushed to the prompt queue that is the async-iterable prompt. Fields: `uuid`, `priority` (`"next"` for steers), `parent_tool_use_id:null` | 2130–2440; steer 16092–16265 | stdin `{"type":"user","message":…,"parent_tool_use_id":null,"uuid":…,"priority":…}`, written as offered (**confirmed**) |
| `setModel(model)` | runner | control_request `set_model {model}` → `{model}` (**confirmed**). Just before the reply the CLI writes a replayed `<local-command-stdout>` user frame |
| `applyFlagSettings({effortLevel, fastMode, ultracode})` | runner | `apply_flag_settings {settings}` → empty success (**confirmed**) |
| `setPermissionMode(mode)` | runner | `set_permission_mode {mode}` → `{mode}`, then `system/status {status:null, permissionMode}` (**confirmed**) |
| `interrupt()` | 15936–16027 | `interrupt` → `{still_queued}`, answered before the turn's closing frames (**confirmed**) |
| `stopTask(taskId)` | runner | `stop_task {task_id}` → `{}` (**confirmed**) |
| `backgroundTasks(toolUseId)` | steer | `background_tasks {tool_use_id}` → `{backgrounded:true}` (**confirmed**) |
| `mcpServerStatus()` | runner | `mcp_status` → `{mcpServers:[…]}` (**confirmed**) |
| `setMcpServers(servers)` | after init, 90 s timeout | `mcp_set_servers {servers}` → `{added, removed, errors}` (**confirmed**) |
| `reconnectMcpServer(name)` | mcpSignIn | `mcp_reconnect {serverName}` (**confirmed**, error reply only) |
| `getContextUsage({detail:"summary"})` | after result, 2 s deadline | `get_context_usage {detail}` (**confirmed**) |
| `readMcpResource(server, uri)` | mcpApps | `mcp_read_resource {serverName, uri}` (**confirmed**, error reply only) |
| `initializationResult()` | runner and probe; 5 min boot timeout | the `response` of the initialize control_response (account, commands, models, …) (**confirmed**) |
| `usage_EXPERIMENTAL_…({skipBehaviors:true})`, `getSettings` | probe only | `get_usage {skip_behaviors:true}` and `get_settings` (**confirmed**) |
| raw `{subtype:"rename_session", title, source:"host"}` (`renameSession`) | `sendClaudeControlRequest` 1169–1187 | **confirmed**; followed by `system/session_title_changed` |
| raw `{subtype:"mcp_call", tool, arguments, result_not_for_model:true}` (`callMcpTool`) | same | **confirmed** → `{content}` |
| raw `{subtype:"list_permission_rules"}` → `{state:{rules:[{behavior, rule, notInEffect}], errors}}` | same | **confirmed** (with no rules: `{state:{rules:[], workspaceDirectories, originalCwd, managedOnly, fileReach}}`) |
| raw `{subtype:"mcp_authenticate", serverName}` → `{authUrl, requiresUserAction}` | same | **confirmed** request, error reply only |
| raw `{subtype:"mcp_oauth_callback_url", serverName, callbackUrl}` | same | verified in upstream's code; not captured |
| `close()` / `[Symbol.asyncDispose]` | interrupt, stop | Close stdin; the SDK then sends SIGTERM after 2 s and SIGKILL 5 s later (**SDK**). T3 kills the process group itself |
| `canUseTool` callback | 14148–14415 | inbound control_request `can_use_tool`, answered with a control_response (**confirmed**). AskUserQuestion and ExitPlanMode arrive this way even in bypass mode |
| `onElicitation` | 14417–14577 | inbound `elicitation` (**confirmed**) |
| `onUserDialog` + `supportedDialogKinds:["resume_return"]` | 14579–14666 | `supportedDialogKinds` goes in `initialize` (**confirmed**); the dialog is an inbound `request_user_dialog {dialog_kind, payload}` (**SDK**, not captured) |
| `hooks.SubagentStart`, `hooks.Stop` | options 2748–2970 | Registered in `initialize` as `hookCallbackIds`, then inbound `hook_callback {callback_id, input}` (**confirmed**). The Stop callback arrives before every normally ending `result` |
| `getSessionMessages` | worker; resume trimming 1580–1631; fork head | Reads `<config>/projects/<slug>/<id>.jsonl`; no CLI process is started (**confirmed**) |
| `forkSession(id, {upToMessageId, dir})` | runner 2464–2530 | Copies the transcript and remaps message UUIDs; no CLI process is started (**confirmed**) |
| `getSubagentMessages` | `subagentLaunchToolUseId`, `subagentModel` | Reads the subagent transcript (inferred) |
| `resolveSettings` | ClaudeCodeModelRoutes; mode availability | Merges user, project, local and managed settings (inferred) |

**How raw requests are sent.** `sendClaudeControlRequest` (1169–1187) uses `Reflect.get(query, "request")`. Its comment says SDK 0.3.316 types `mcp_call` and `list_permission_rules` but has no Query method for them. The SDK's own type file lists the same subtypes (`sdk.d.ts:5311`); see note 20, section 4.

### 2.4 Query options (`makeClaudeQueryOptions`, 2748–2970)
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
- **`settings`**: merged from `--settings`, the model selection and `autoCompactWindow`. Its env block carries `ANTHROPIC_DEFAULT_<ALIAS>_MODEL`, `CLAUDE_CODE_AUTO_COMPACT_WINDOW` and `ENABLE_TOOL_SEARCH`. CLI: `--settings <json>`, the last argument.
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

### 3.1 Spawn (444–752)
`spawnClaudeCodeProcess` calls `spawnClaudeProcessGroup` (499–562):
- It runs `/bin/sh -c` with a group-watch script.
- fd 4 gates the exec until the pid is registered.
- EOF on fd 3 sends SIGTERM to the group, then SIGKILL after five seconds.
- The CLI is detached.
- stderr is kept as a 2048-byte tail.
- The group is SIGKILLed on exit.

Without a scope, one process-table poll serves all active CLIs (563–752, 1796–1889). It follows each CLI's tree and any still-identical descendants already seen, even if they have been reparented. The poll leaves a CLI idle after one final read on a result, and resumes for an offered prompt or assistant message (2194–2220). Close refreshes the tree before shutting stdin (2414–2420). On exit, the runner takes another table, kills the surviving tree, then checks processes no older than the CLI for the exact `T3CODE_CLAUDE_CLI` launch-environment entry. Those checks find jobs that left the tree before the poll saw them. A descendant leading its own group is killed as a group. Windows uses a SpawnWorker. Native binaries can run under the Linux agent-scope wrapper; scoped launches use systemd to stop leftover jobs instead of the marker poll (1953–2016).

### 3.2 Runner `openQuery` (1894–2140)
1. **Trim history on resume.** Call `getSessionMessages` (through the worker when needed). Trim trailing abort rows and choose `resumeSessionAt`. `claudeResumeSessionAt` (1580–1631) strips "[Request interrupted by user]" rows and `isQueuedCommand` rows.
2. **Set env:**
   - `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` and `CLAUDE_CODE_RESUME_REASON=user_resume`, both under one condition: the open has `resume` set and the history does not end on a `<synthetic>` failed request (1938–1946);
   - `AGENT_THREAD_ENV` (`T3CODE_THREAD_ID`);
   - `CLAUDE_CODE_TASK_LIST_ID` (the value already there, trimmed; the threadId when it is missing or blank).

   `MCP_CONNECTION_NONBLOCKING=0` on resume is not set here: the adapter puts it in the options' environment before the runner sees them (`claudeQueryEnvironment`, 2606–2627). `T3CODE_CLAUDE_CLI` is added in the spawn hook (1996–2000). Note 20, section 3.3, has the whole environment as a launch oracle saw it.
3. **Start the CLI and connect MCP.** Call `query()`. If mcpServers is set, await `initializationResult()` (5 min boot timeout), report startupPhase `"mcp"`, then call `setMcpServers(mcpServers)` (90 s timeout). Credentials therefore travel over stdin, never argv.
4. **Retry on timeout.** If the session is not resumed, the retry uses a new sessionId, because a fresh id may already have a transcript.
5. **Classify errors:**
   - root refusal of bypass, read from stderr;
   - `"No conversation found with session ID:"` → `ClaudeConversationNotFoundError`;
   - an SDK error with `errorClass` `process_exited_nonzero` or `process_killed_by_signal` and a `telemetryMessage` → `ClaudeCodeStartupExitError`.
6. **Iterate the query directly** (`claudeQueryMessages`, 1339). The raw generator's `return()` deadlocks.
7. **Suppress the canUseTool "shadowed" warning** (1736–1754).

The protocol logging helpers are at 1343–1545.

### 3.3 Adapter `openQuery` (14825–15388)
- **Continuation turns** keep the live process.
- **Reuse** depends on four things:
  - `claudeEffectiveQueryPolicyKey` matches (policy, MCP allowedTools, mcpServers, skill settings, workspace);
  - the transcript is not stale (a terminal `claude --resume` did not append messages);
  - the program has not been updated;
  - the live selection.
- **Live selection changes.** A changed model or flags is applied with `setModel` / `applyFlagSettings` when `canApplyClaudeSelectionLive` allows it: same thinking setting, effort not cleared, same pinned alias.
- **After a denied ExitPlanMode**, `setPermissionMode` restores the mode the session was opened with.
- **Replacing a process while background work runs** fails with `ClaudeBackgroundWorkBlocksQueryReplacementError`.
- **`shouldResume`** is true when the head is pinned, the session was opened before, or turns have been persisted.
- **Per-frame loop:**
  - records emitted uuids;
  - adopts a new `session_id` from init (e.g. after /clear);
  - reads init's `permissionMode`, capabilities, `claude_code_version` and `mcp_servers`;
  - on `result`, updates the model ledger and reported context windows.
- **On stream exit**, it finalizes the active turn and ends subagents. If the process exits before init, `claudeQueryLeftNoSession` applies.

### 3.4 Turn start (`startTurn`, 15390–15935)
- Each turn gets a fresh prompt uuid (null for provider continuation turns). The native turn id is `turn:${attemptId}`, which is synthetic.
- The message is built from:
  - skill dispatch;
  - images as base64 (gif, jpeg, png, webp);
  - PDFs as document blocks within a 100-page / 28 MB budget;
  - app context as `<external_key>` blocks;
  - an effort prefix.
- Then `openQuery` (reuse or replace), then `applySessionTitle` (`rename_session`), then attach and offer.
- Resume and continuation turns drain the wake buffer instead of offering.

### 3.5 Interrupt, stop, restart (15936–16027)
- Interrupt: `query.interrupt()` (10 s), then `query.close`, then wait up to 10 s for exit, else `ProviderAdapterInterruptTimeoutError`.
- Stop always kills the process.
- `requestRuntimeRestart` without a turn closes the live query.

### 3.6 Steer (16092–16265)
- A steer that names a skill is declined.
- The steer is sent with a uuid and `priority:"next"`.
- First, `backgroundTasks(toolUseId)` is called for foreground subagents (5 s deadline). The selection may be applied live.
- The steer is registered in `pendingSteers` before it is offered.
- `markSteersAccepted` (10807–10864) accepts a steer on `command_lifecycle` "started" or on echoed `user_message_uuid(s)`.
- cancelled, discarded or refused → the steer is dropped and its attachment budget refunded.

### 3.7 Rollback, fork, resume, other runtime methods (16358–17090)
- **`rollbackThread`:** close the live query. Resolve the cursor to the turn's last root assistant uuid and store it in `nativeConversationHeadRef`; the next open uses it as `resumeSessionAt`. Rolling back to thread_start with no fork head allocates a new session id.
- **`forkThread`:** close the source query, call `forkSession` with `upToMessageId`, and mark the new id as opened. The runner (2464–2530) then calls `getSessionMessages` to capture the head uuid, because the SDK remaps copied UUIDs.
- **`resumeThread`:** checks for the transcript at `<CLAUDE_CONFIG_DIR or ~/.claude>/projects/*/<id>.jsonl`. "empty" or "missing" for an imported session is an error.
- **`hasPendingBackgroundWork`:** true for scheduled wakeups, held notifications, roster entries, running subagents or wake buffers. `backgroundTasksEndWithProcess: true`.
- **mcpApps:**
  - `listTools`;
  - `callTool`, which is refused if any deny rule may cover the tool (because `mcp_call` skips permission checks);
  - `readResource`.
- **mcpSignIn:** start (`mcp_authenticate`), complete (`mcp_oauth_callback_url`), reconnect.
- **Stopping work:**
  - `stopTask` stops workflows;
  - `stopSubagent` calls stopTask, then awaits the native outcome (2 s).
- **`readThreadSnapshot`** is unsupported.
- **`compactThread`** sends "/compact".

### 3.8 Capabilities (753–851)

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

### 4.2 Echo gate (`handleSdkMessage`, 13997–14146)
- `promptEchoMode` is one of `unknown`, `acknowledged`, `early`, `result_only`.
- Root frames are held until the prompt uuid is echoed. Held frames are released early for AskUserQuestion or an approval inside `canUseTool`.
- A `result` for another turn is buffered as a wake or dropped.
- `command_lifecycle` "completed" without "started" fails the turn ("acknowledged but never started").

### 4.3 Frame handler (`handleSdkMessageFrame`, 12175–13888)

**Turn-independent frames**

| Frame | Mapping |
|---|---|
| `prompt_suggestion` | `prompt_suggestion.updated` (`apps/server/src/orchestration-v2/Adapters/promptSuggestion.ts`) |
| `rate_limit_event` | `onUsageLimits`. A rejected status without overage also gives a system_notice "usage limit… paused until" |
| any frame with no active turn | wake buffering and roster updates |

**Turn start and status**

| Frame | Mapping |
|---|---|
| `system/status requesting`, or `command_lifecycle` started | startupPhase "connecting", plus an unanswered-request watchdog (`PROVIDER_RETRY_BUDGET_MS`) |
| `system/ui_panes` with `focus_requested_id` | fail the turn and close |

**Synthetic and hook text**

| Frame | Mapping |
|---|---|
| synthetic user "Stop hook feedback:\n" | notification item |
| `<synthetic>` assistant text "Goal set: ", "Goal active: ", "Goal cleared after an unrecoverable error (" | /goal tracking |

**Streaming text and thinking**

| Frame | Mapping |
|---|---|
| `stream_event` message_start, message_delta, content_block_start/delta/stop (thinking, text) | coalesced deltas (`ProviderTextDeltaCoalescer.ts`). Item ids are `${msgId}:text:N` and `${msgId}:thinking:N`. Usage is taken from message_start and message_delta (merge semantics) |
| `assistant` snapshot | reconciled with the streamed text. On Claude 5.1+, the second thinking block before a tool_use is published as text (`claudeWritesUpdatesAsThinking`) |
| assistant `error: "rate_limit"` (`api_error_params.rate_limit_info`), `"authentication_failed"` | usage-limit and auth handling |

**Compaction and context**

| Frame | Mapping |
|---|---|
| `system/status` with compact_result, or status null | compaction item status |
| `conversation_reset` | usage reset |
| `compact_boundary`, `status: compacting` | compaction item with pre/post tokens |

**Notices and retries**

| Frame | Mapping |
|---|---|
| `system/model_refusal_fallback`, `system/informational` (non-info) | system_notice. "Stop says: " notices are skipped |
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
| `tool_use` other | tool call start. Presentation comes from `tool_use_meta` |
| `tool_result` (user frames, plus assistant server-tool results) | settle the call using structured `tool_use_result` and `tool_result_meta.non_execution_kind`. Includes MCP app capture |
| TaskCreate / TaskUpdate / TaskList results | update the todo list from `<config>/tasks/<listId>/N.json` |
| subagent assistant text and thinking | child-thread messages |

**Result**

`result` runs four steps in order:
1. steer continuation (`terminal_reason` aborted_streaming or aborted_tools);
2. `getContextUsage` breakdown (2 s);
3. usage-limit classification and `providerFailureFromResult`;
4. `finalizeActiveTurn` → `turn.terminal`.

Other system frames seen in fixtures: `thinking_tokens`, `hook_started`, `hook_response`, `task_updated`, `commands_changed`. Their handling is not separately noted here.

### 4.4 Tool classification (4433–4458)

| Tool | Becomes |
|---|---|
| bash | command_execution |
| edit, multiedit, notebookedit, write | file_change |
| read, glob, grep, ls | dynamic_tool, request kind file-read |
| webfetch, websearch | web_search (WebSearchOutput parsed) |
| agent, task, todowrite, toolsearch, monitor, sendmessage, taskstop | dynamic_tool command |
| unknown | dynamic_tool command |

### 4.5 Wake buffering (partly read: 11560–11760)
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

### 5.1 Mode mapping (`permissionModeForClaudeRuntimePolicy`, 4049–4096)
- **interactionMode `plan`** → `plan`.
- **approvalPolicy `never`:**
  - readOnly → `dontAsk`;
  - dangerFullAccess or externalSandbox → `bypassPermissions`;
  - otherwise by runtimeMode: approval-required → `dontAsk`, auto-accept-edits → `acceptEdits`, else `bypassPermissions`.
- **Any other explicit approvalPolicy** → `default`.
- **Sandbox:** readOnly → `dontAsk`; dangerFullAccess → `default` if approval-required, else `bypassPermissions`.
- **runtimeMode:** approval-required → `default`, auto-accept-edits → `acceptEdits`, auto → `auto`, full-access → `bypassPermissions`.

### 5.2 Query policy (`claudeRuntimeQueryPolicyForRuntimePolicy`, 4118–4164)
- Bypass is downgraded to `auto` (or `default`) when settings disable it, via `resolveClaudeModeAvailability`. That function reads `remote-settings.json` plus SDK `resolveSettings`.
- readOnly limits tools to Read, Glob and Grep.
- `installPermissionCallback` is computed. Plan mode always installs the callback.
- A launch-arg `--permission-mode` or `--dangerously-skip-permissions` overrides all of this.

### 5.3 `canUseTool` (14148–14415)
The checks run in this order:
1. No active turn → deny.
2. `Agent` → remember the subagent launch.
3. Otherwise, make sure the tool call has started.
4. `AskUserQuestion` → a user_input runtime request. The answer is `updatedInput: {questions, answers: {q: "a, b"}}`.
5. `ExitPlanMode` → emit a proposed_plan projection, then deny with "The client captured your proposed plan…".
6. Plan mode with approvalPolicy never → deny.
7. Approval not required → allow.
8. Bash under bypass with no matched ask rule and a "Dangerous rm" safety reason → deny with an explanation. The match is on text, because the SDK drops `decision_reason_type` and the dangerousRemoval discriminator.
9. Otherwise, an approval request:
   - prompt = command, title, description, decisionReason or a summary;
   - presentation adds `fullAccessOverride` (provider_check or ask_rule);
   - under `suppressAlwaysAllowRule`, only Decline / Approve are offered.

An abort signal resolves the request as cancel.

### 5.4 Reply (`permissionResultFromDecision`, 5236–5278)

| Decision | Result |
|---|---|
| accept | `{behavior:"allow", updatedInput, toolUseID, decisionClassification:"user_temporary"}` |
| acceptForSession | `"user_permanent"` plus `updatedPermissions` (see below) |
| decline / cancel | `{behavior:"deny", message, toolUseID, decisionClassification:"user_reject", interrupt: true if cancel}` |

For acceptForSession, `updatedPermissions` is built from the suggestions:
- destination is set to `"session"`;
- `setMode` entries are dropped under a managed ceiling;
- when there are no suggestions, a default `addRules` for the tool is used.

### 5.5 Elicitation and user dialog
- **`onElicitation` (14417–14577).** An MCP elicitation becomes an approval card: Cancel / Decline / Always allow this session / Approve. Accept fills the form from the schema, with defaults stripped. T3's own server requests go through `mcpSessions.findApprovalRequest` and `answerApprovalRequests`; their card has no "Always allow this session" and shows the kept request's `pushHooks` instead of an app name. A form with no one-time approval answer (URL mode, a form asking for a value) and a request outside a turn are answered cancel with no card. "Always allow this session" grants the server and message pair (`mcpElicitationSessionGrants`), and a repeat is accepted with no card. When the SDK aborts a pending card, it is cancelled as node, turn item, then runtime request. It never returns null. talia checks the acceptance under Node and replays upstream's 7 tests of `describe("MCP elicitations")` as unit tapes.
- **`onUserDialog` (14579–14666).** Only `resume_return` is handled. If idle compaction is "off", it continues. Otherwise it asks an AskUserQuestion with compact / keep / never answers.

---

## 6. MCP injection (`claudeMcpQueryOverrides`, 3081–3126)
- **T3's server:** `mcpServers["t3-code"] = {type:"http", url: <session endpoint>, headers:{Authorization}, timeout: 65 min}`.
- **User servers:** stdio, or http with OAuth clientId/secret.
- **allowedTools** gets `mcp__t3-code__*`. Under a readOnly sandbox it gets a read-only list instead (3050–3070).
- **Disabled skills** go into `settings.skillOverrides` as "off".
- **Delivery** is `setMcpServers` after init, not argv. `MCP_CONNECTION_NONBLOCKING=0` is set on resume.
- There is no in-process SDK MCP server.
- **Probe:** `mcpServers:{}`, `strictMcpConfig`, `ENABLE_CLAUDEAI_MCP_SERVERS=false`, `CLAUDE_CODE_AUTO_CONNECT_IDE=0`.

---

## 7. Usage, quota, errors, auth, versions

### Usage
- Comes from stream `message_start` / `message_delta`, result usage, and the `getContextUsage` breakdown.
- Advisor iterations double-count.

### Usage limits
- Window labels: `five_hour`, `seven_day`, `seven_day_opus`, `seven_day_sonnet`, `seven_day_overage_included`, `overage`.
- Implementation in `apps/server/src/provider/claudeUsageLimits.ts` (not read).

### Turn status (`terminalStatusFromResult`, 5444)
- `aborted_*` → interrupted.
- Success with `api_error_status` 529 or 429, a known terminal_reason, or `is_error` with a hint → failed.
- Error subtypes: "interrupt" → interrupted, "cancel" → cancelled.

### Terminal result errors (`terminalResultError`)
`api_error`, `malformed_tool_use_exhausted`, `budget_exhausted`, `structured_output_retry_exhausted`, `tool_deferred_unavailable`, `turn_setup_failed`, `blocking_limit`, `rapid_refill_breaker`, `prompt_too_long`, `image_error`, `model_error`.

### Provider failures (`providerFailureFromResult`, 5651)
- 429 → usage_limit.
- Gateway 503/429 "reset after Xh Ym Zs" regex.
- CLIProxyAPI "All credentials… cooling down" regex.
- `[ede_diagnostic]` errors are filtered.
- `claudeRewrittenVersion` detects a proxy rewriting the CLI version ("API Error: 400 Claude Code X does not support this model; version Y").

### Auth
- From the initialize `account` (email, subscriptionType, tokenSource, apiKeySource, apiProvider).
- Assistant `error: "authentication_failed"` is also handled.
- Settings sign-in (`apps/server/src/provider/ClaudeAuth.ts:29–326`) owns a separate `claude auth login --<method>` process, not an SDK query. `callbackMode: "server"` captures the URL opened through `BROWSER`; other clients get the URL printed with `BROWSER=true` and paste a one-time code through `provider.auth.complete`. Claude does not take a `provider.auth.respond` interaction or support removing an individual method. Login success requires `claude auth status --json` to exit zero and report `loggedIn: true`.
- The shared controller (`packages/provider-core/src/server/providerAuthFlow.ts:253–532`) scopes the URL, interaction, expiry and flow id to the authenticated session that started the flow. `apps/server/src/provider/ProviderAuthService.ts:81–198,226–307` serializes credential changes, releases sessions by provider binding rather than current model selection, and invalidates other instances sharing those credentials. Claude binds by canonical config directory (`apps/server/src/provider/Drivers/ClaudeHome.ts:154–167`, `ClaudeDriver.ts:456–465`).

### Versions
- `claude --version`.
- Per-model `compatibility.minVersion` in `apps/server/src/provider/model-manifest.json` (e.g. claudeCode 2.1.280, 2.1.284, 2.1.321, 2.1.257, 2.1.169, 2.1.219), enforced by `ClaudeModelCatalog`.
- `CLAUDE_RESUME_RESTORES_MODEL_LEDGER_VERSION = "2.1.280"` (5626).

---

## 8. Structural map of CAV2

| Lines | Contents |
|---|---|
| 1–444 | imports, usage helpers |
| 444–752 | process-group spawn, descendant tracking |
| 753–851 | capabilities |
| 853–1340 | runner types, errors, raw control requests (1169–1187), MCP app helpers, `claudeQueryMessages` (1339) |
| 1343–1545 | protocol logging |
| 1546–1755 | history and resume trimming, worker, warning suppression |
| 1756–2576 | `layerQueryRunner` (the real SDK seam): openQuery 1852–2130, session impl 2130–2440, fork 2464–2530 |
| 2578–2740 | live selection, env, tool-search, sleep-timer parsing |
| 2748–3170 | query options, launch args, MCP overrides |
| 3172–3530 | goal, thread and cursor helpers |
| 3530–3975 | user message and attachments |
| 3976–4560 | tool types, permission policy, mode availability, tool classification |
| 4554–5200 | background tasks, tool output parsing, subagent result text |
| 5197–5400 | approvals and elicitation |
| 5394–5760 | result and failure classification |
| 5756–5890 | artifacts, usage limits |
| 5893–6528 | state interfaces, subagent launch, questions, todos, task list |
| 6564–17100 | `makeClaudeAdapterV2` (breakdown below) |
| 17101–17167 | driver create |

Inside `makeClaudeAdapterV2`, `openSession` starts at 6830:

| Lines | Contents |
|---|---|
| 6846–7490 | ~70 state Refs and Maps |
| 7490–12175 | helpers (first pass known only by name): ID helpers, roster and wake state, subagent node updates, workflow members, tool-call artifacts, MCP app capture, transcript followers, approval artifacts, `markSteersAccepted` (10807–10864), `bufferWakeMessage`, `offerWakeContinuation`, `applyBackgroundTaskRosterMessage` |
| 12175–13888 | frame handler |
| 13890–14147 | routing and echo gate |
| 14148–14670 | callbacks |
| 14825–15388 | openQuery |
| 15390 | startTurn |
| 15936 | interrupt |
| 16092 | steer |
| 16358–17090 | runtime methods |

---

## 9. Fixture format and translation feasibility

### 9.1 Format
Transcripts live at `apps/server/src/orchestration-v2/testkit/fixtures/<scenario>/claude_transcript.ndjson`. The types are in `apps/server/src/orchestration-v2/testkit/ProviderReplayFixtures.ts`. Each file is ndjson with four record types:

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

### 9.3 Matching rules (`apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.testkit.ts` 280–1000)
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
  - `getContextUsage` fails;
  - MCP methods die;
  - `close` → void;
  - `subagentModel` → null;
  - `allocateSessionId` = metadata `nativeSessionId`.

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

1. **Iterate the Query directly.** The raw generator's `return()` deadlocks (1339).
2. **The SDK has no deadline on control requests, and the CLI waits about 30 s per MCP server.** T3 adds its own timeouts: 5 min init, 90 s setMcpServers, 10 s interrupt, 10 s exit wait, 2 s context usage, 5 s backgroundTasks, 2 s stopSubagent outcome.
3. **Some replayed frames are not prompt echoes.** The setModel reply is a replayed `<local-command-stdout>` user frame, and a `/compact` echo is not a reply either.
4. **Claude 5.1+ writes pre-tool prose as thinking.**
5. **Results can belong to other turns (wakes).** Empty task-notification results have `num_turns 0`.
6. **The CLI holds a steer behind a running foreground tool, and "now" priority cancels tools.** T3 uses "next" and calls `backgroundTasks` first.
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
- How does the code in 7000–10770 and the rest of 11300–12175 behave: roster and wake state, transcript followers, approval artifacts, MCP app capture?

---

## 13. What was read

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
