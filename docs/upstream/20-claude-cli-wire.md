> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's; `~` marks a range whose content changed. The captures were not re-recorded.

# The `claude` CLI on the wire: launch, stream-JSON messages, control protocol, and how the recordings map to them
- Source: pingdotgg/t3code at commit 5c94125ba; `@anthropic-ai/claude-agent-sdk` 0.3.321 as installed in the upstream checkout; captures of `claude` 2.1.337 made 2026-12-07
- Scope: the SDK's `sdk.d.ts` (types) and the parts of `sdk.mjs` that build the command line and run the control protocol; upstream's `ClaudeAdapterV2.ts` option and runner code; 18 captured scenarios in [`verifier/claude-cli/captures/`](../../verifier/claude-cli/README.md); the 37 Claude recordings in `verifier/expected/claudeAgent/`
- Pass: measured. Every statement marked **captured** was seen in real traffic.
- Later pass (talia-claude, the client built from this note): statements marked **oracle** were seen by running upstream's own option building and runner, and the SDK, against a fake `claude` that records how it is started (`crates/talia-claude/tests/oracle/`; its output is `crates/talia-claude/tests/fixtures/launch-oracle.json`). Section 12 lists what that pass corrected here.

## Changed since 5c94125b

**The Agent SDK did not change** (0.3.321 at both commits, same `^0.3.321` range, no patch file), so what the SDK does is as described: argv order, environment rules, `initialize`, the control protocol, how frames are parsed and which are dropped. The CLI is whatever the user has installed (2.1.353 on this machine on 2026-12-21; the captures are 2.1.337 and were not redone).

What changed is what upstream asks the SDK for:

- **Files.** `ClaudeAdapterV2.ts` is now `ClaudeAdapter.ts` ("CAV2" below). The runner's types and capabilities moved to `ClaudeAdapterSupport.ts`, the mode-availability reader to `ClaudeModeAvailability.ts`. Upstream's replay fixtures moved to `apps/server/testkit/fixtures/`; the `claude_transcript.ndjson` files are byte-identical. `verifier/expected/` was generated at 5c94125b and not regenerated.
- **`get_context_usage` is no longer sent after each `result`.** It is sent only when the server setting `backgroundCompactionEnabled` is on (default off), at most once per turn, for `autoCompactThreshold` alone. The context breakdown upstream used to build from it is gone.
- **Background compaction** (same setting) adds `get_settings` + `apply_flag_settings {precomputeCompactionEnabled:false}` on the live CLI, and starts a **second CLI process** that resumes a copy of the session and is given `/compact` (note 07, section 3.8).
- **Steering** no longer waits for `background_tasks` before the `user` line: the line is written first (section 6.5). A steer that looks like a path (`/a/b …`) carries `"client_composed": true`.
- **Resume prompt:** the line sent to continue a cut turn now has the text `Continue from where you left off.` instead of empty content.
- **Environment:** the thread's runtime-policy variables are merged in; `CLAUDE_CODE_ENABLE_CFC=1` is added when browser tools are on and the Chrome extension is found (`ClaudeAdapter.ts` `resolveClaudeInChrome`).
- **`--settings`** may carry `deniedMcpServers` (MCP servers switched off for the thread) beside `skillOverrides`.
- **`initialize`:** `appendSystemPrompt` has new text (browser, home-widget and wait instructions); `SubagentStart` is registered when browser **or** device tools are on; `promptSuggestions` follows a stricter rule (section 4.3).
- **MCP registration** gets a third attempt without the user's own servers (section 3.5).
- **Probe:** `--settings` can be a private temp file instead of inline JSON (section 3.2).
- **Watch script:** prepends `/usr/bin:/bin` to `PATH` in the watchdog subshell.
- **Fork** always runs in upstream's history worker, and no longer reads the fork back for its head message.

## How to use this note

Upstream never writes to the `claude` process itself. It calls Anthropic's JavaScript SDK, and the SDK spawns `claude` and exchanges one JSON object per line over stdin and stdout. talia will do what the SDK does. This note is the specification for that: the command line, the environment, every message in both directions, and which of those messages each entry of upstream's recordings stands for.

Markings used below:

- **captured**: seen in the captures. The capture name is given, for example (`permission`). A capture is `verifier/claude-cli/captures/<name>/wire-<n>.ndjson`; each line is `{"t": ms, "dir": "stdin"|"stdout", "msg": {...}}`.
- **SDK**: read in the SDK source, not seen on the wire.
- **adapter**: read in upstream's adapter code.
- **not captured**: neither seen nor forced; section 8 lists these with reasons.
- **oracle**: seen in the launch oracle's output (see the header). It shows the command line, the environment, the working directory and the first lines written, for 23 sets of options; no real CLI runs in it.

Conventions:

- "CAV2" is `apps/server/src/orchestration-v2/Adapters/ClaudeAdapter.ts` in the upstream checkout. Bare line numbers refer to it.
- "The SDK" is `node_modules/.pnpm/@anthropic-ai+claude-agent-sdk@0.3.321_*/node_modules/@anthropic-ai/claude-agent-sdk/` in the upstream checkout. `sdk.d.ts:N` is a line of its type file. `sdk.mjs` is minified to a few very long lines, so it is cited by the name of the minified class or by a string to search for.
- "Client" means whatever drives the CLI: the SDK today, talia later. `>>` is a line the client writes to the CLI's stdin, `<<` a line the CLI writes to stdout.
- Ids in examples are the scrubber's placeholders (section 9).

---

## 1. Summary

- **The SDK source is in the checkout** once dependencies are installed, with a 10,547-line documented type file. Note 07 said it was not. Every control message name that note marked "inferred" or "unknown" is now confirmed from the SDK source, and all but one (`request_user_dialog`) were also captured.
- **Upstream always runs the user's installed `claude`**, never a binary bundled with the SDK. The SDK version pinned is 0.3.321; the CLI here is 2.1.337. The recordings were made with CLI 2.1.111 to 2.1.326.
- **The command line is short.** Session-wide settings go on argv (`--model=`, `--permission-mode=`, `--session-id=` or `--resume=`, `--settings <json>`, …). The system prompt addition, the title, the hooks and the list of supported dialogs do **not** go on argv: they travel in the first message, the `initialize` control request.
- **The protocol is two streams of JSON lines plus a request/response layer on top of them.** Either side may send `control_request`; the other answers with `control_response` carrying the same `request_id`. The client asks for things such as `interrupt` and `set_model`. The CLI asks for permission decisions (`can_use_tool`), hook results (`hook_callback`), MCP traffic for client-hosted servers (`mcp_message`) and MCP form answers (`elicitation`).
- **Nothing waits for `initialize` to be answered.** The SDK writes `initialize` and then the first prompt immediately; the CLI answers about 0.6 to 1 s later and runs the prompt.
- **A turn has a fixed frame order** (section 6.1), and a turn the CLI starts by itself after background work finishes has no prompt and no `command_lifecycle` frames (section 6.6).
- **The recordings are one level above the wire** and translate mechanically: `query.open` is the spawn plus `initialize`, `prompt.offer` is one `user` line, `permission.request` and `permission.response` are a `can_use_tool` request and its response, every other `query.*` is one control request, and every inbound frame other than `permission.request` is a stdout line unchanged (section 7).

---

## 2. Versions, and which binary runs

| Thing | Version | Evidence |
|---|---|---|
| SDK pinned by upstream | `^0.3.321`, installed 0.3.321 | `apps/server/package.json:37`; the SDK's `package.json` |
| CLI the SDK was built with | 2.1.321 (`claudeCodeVersion` in the SDK's `package.json`) | not installed, see below |
| CLI on this machine | 2.1.337 | `claude --version`; `claude_code_version` in every captured `system/init` |
| CLI in the recordings | 2.1.111 (15 recordings), 2.1.183, 2.1.219, 2.1.268, 2.1.280, 2.1.281, 2.1.282, 2.1.285, 2.1.322, 2.1.326 | `claude_code_version` in the recorded `system/init` frames |
| SDK in the recordings | 0.2.111 and 0.3.276 | `transcript.version` (note 07, section 9.1) |

**Bundled or PATH.** The SDK normally ships a platform binary as an optional dependency. Upstream removes those packages (`pnpm-workspace.yaml:179–187`, with the comment "The SDK always receives the user's Claude executable, so its bundled binaries are unused.") and always passes `pathToClaudeCodeExecutable` from its settings (`settings.binaryPath`). So the CLI version is whatever the user has installed, and it drifts independently of the SDK. talia inherits this: it must tolerate fields and frame kinds it does not know.

**How the SDK executes the path** (**SDK**, `sdk.mjs`, search for `process_exited_nonzero` to find the transport class). A path ending in `.js`, `.mjs`, `.ts`, `.tsx` or `.jsx` is run through `node` (or `bun`); anything else is executed directly. The capture wrapper has no extension for this reason.

---

## 3. Launch

### 3.1 The command line

The SDK builds argv in a fixed order (**SDK**, transport class `initialize`; the captured command lines in every `launch-<n>.json` agree with it). It always starts with:

```
--output-format stream-json --verbose --input-format stream-json
```

Then, in this order, one item per option that is set. "Upstream" says whether upstream's session options (`makeClaudeQueryOptions`, ~2691–2939) set it.

| SDK option | argv | Upstream | Seen |
|---|---|---|---|
| `thinking: {type:"adaptive", display}` | `--thinking=adaptive` then `--thinking-display=<display>` | yes, `display:"summarized"` | captured |
| `thinking: {type:"enabled", budgetTokens}` / `maxThinkingTokens` | `--max-thinking-tokens=N`; with both set, the budget of `thinking` | no | oracle |
| `thinking: {type:"disabled"}` | `--thinking=disabled` | no | SDK |
| `effort` | `--effort=<level>` | when the selection has one, which the model catalog decides (in the oracle: `high` for `claude-sonnet-4-6`, `medium` for `claude-opus-5-5`) | oracle |
| `maxTurns`, `maxBudgetUsd`, `taskBudget` | `--max-turns=`, `--max-budget-usd=`, `--task-budget=` | no | SDK; `--max-turns` oracle |
| `model` | `--model=<id>` | yes | captured |
| `agent`, `betas`, `outputFormat` | `--agent=`, `--betas=a,b`, `--json-schema=<json>` | no | SDK |
| `debugFile` / `debug` | `--debug-file=<path>` / `--debug` | no | SDK |
| `canUseTool` | `--permission-prompt-tool=stdio` | yes, always | captured |
| `permissionPromptToolName` | `--permission-prompt-tool=<name>` | no | oracle |
| `continue` | `--continue` | no | oracle |
| `resume` | `--resume=<session id>` | on resume | captured (`resume`) |
| `allowedTools` | `--allowedTools=a,b` | when not empty | oracle |
| `disallowedTools` | `--disallowedTools=a,b` | when not empty | oracle |
| `tools` as a list | `--tools=a,b` | for a read-only runtime policy (`claudeRuntimeQueryPolicyForRuntimePolicy`, ~4091–4140: `Read`, `Glob`, `Grep`) | oracle |
| `tools: {type:"preset", preset:"claude_code"}` | `--tools=default` | yes | captured |
| `mcpServers` (process, http, sse) | two arguments, `--mcp-config` and `{"mcpServers":{…}}`, only when at least one is not SDK-hosted | **no**: the runner removes them first (section 3.5) | oracle |
| `settingSources` | `--setting-sources=a,b`; an empty list gives `--setting-sources=` (**oracle**) | only the capability probe | captured (`probe`) |
| `strictMcpConfig` | `--strict-mcp-config` | only the probe | captured (`probe`) |
| `permissionMode` | `--permission-mode=<mode>` | yes, always | captured |
| `allowDangerouslySkipPermissions` | `--allow-dangerously-skip-permissions` | when bypass is allowed | captured |
| `fallbackModel` | `--fallback-model=<id>` | no | oracle |
| `includeHookEvents` | `--include-hook-events` | no | captured (`session-hook`, second process) |
| `includePartialMessages` | `--include-partial-messages` | yes, always | captured |
| `additionalDirectories` | one `--add-dir=<path>` each | yes: cwd, extra roots, attachments directory | captured |
| `plugins` | `--plugin-dir=<path>` each | from launch args | oracle |
| `forkSession` | `--fork-session` | **no** (section 6.9) | oracle |
| `resumeSessionAt` | `--resume-session-at=<message uuid>` | when history is trimmed | captured (`resume`, third process) |
| `sessionId` | `--session-id=<uuid>` | on a fresh session | captured |
| `persistSession: false` | `--no-session-persistence` | only the probe | captured (`probe`) |
| `extraArgs` and `settings` | appended last, see below | yes | captured |

`extraArgs` is a map. A `null` value becomes `--key`. Any other value becomes two arguments, `--key value`, except that a value that starts with `-` and is longer than one character is joined as `--key=value` (**SDK**; **oracle**: `--max-budget-usd=-1` beside `--debug-file /tmp/…`). The `settings` option is merged into this map under the key `settings`, as a JSON string when it is an object. So the tail of every captured session command line is:

```
--thinking-display summarized --settings {"showThinkingSummaries":true}
```

`--thinking-display` therefore appears twice, once from `thinking` and once from upstream's `extraArgs` (2957). An empty `allowedTools` list and an empty `mcpServers` object produce no flag (**captured**, `probe`).

Two more tails (**oracle**). With thinking switched off in the model selection there is no `--thinking` flag at all and the tail is `--settings {"alwaysThinkingEnabled":false}`. With `--thinking-display omitted` in the instance's launch arguments there is no `--thinking` flag either, the tail is `--thinking-display omitted`, and no `--settings` is passed unless something else needs one. Launch arguments that upstream does not interpret pass through `extraArgs` in the order they were written, before `--thinking-display` and `--settings`.

Options that produce **no** argv because they are sent in `initialize` (section 4.3): `systemPrompt` and its `append`, `title`, `hooks`, `promptSuggestions`, `supportedDialogKinds`, `agents`, SDK-hosted MCP servers. `cwd` is the working directory of the child process, not a flag. `onUserDialog`, `onElicitation`, `canUseTool` and hook functions stay in the client.

### 3.2 Captured command lines

Fresh session (`plain`):

```
claude --output-format stream-json --verbose --input-format stream-json
  --thinking=adaptive --thinking-display=summarized --model=claude-haiku-5-5
  --permission-prompt-tool=stdio --tools=default --permission-mode=bypassPermissions
  --allow-dangerously-skip-permissions --include-partial-messages --add-dir=/work/plain
  --session-id=00000000-0000-4000-8000-000000000001
  --thinking-display summarized --settings {"showThinkingSummaries":true}
```

Resume (`resume`, second process): the same with `--resume=<id>` after `--permission-prompt-tool=stdio` and no `--session-id`. With trimmed history (third process) `--resume-session-at=<uuid>` follows the `--add-dir` arguments.

Capability probe (`probe`, options from `ClaudeProvider.ts:~266–304`):

```
claude --output-format stream-json --verbose --input-format stream-json
  --setting-sources=user,project,local --strict-mcp-config --no-session-persistence
  --settings {"disableAllHooks":true}
```

At the pin, when the instance's launch `--settings` sets `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` or `ANTHROPIC_BASE_URL` (inline JSON, absolute or `~/` path), the last argument is the path of a mode-0600 temp file holding `{"disableAllHooks":true,"env":{…}}`.

A T3 Code session that was running on this machine during the study had the same shape, with `--effort=high`, `--allowedTools=mcp__t3-code__*`, a second `--add-dir` for the attachments directory, and a larger `--settings` object (`fastMode`, `autoCompactWindow`, an `env` block, `showThinkingSummaries`). That is corroboration from the real product, not a capture; it is not in the repository.

### 3.3 Environment

**What the SDK does** (**SDK**). If the `env` option is given it replaces `process.env` entirely as the base. On top of the base the SDK:

- sets `CLAUDE_CODE_ENTRYPOINT=sdk-ts` if the variable is missing or empty;
- sets `CLAUDE_AGENT_SDK_VERSION=0.3.321` if missing or empty (and, as a side effect, sets it in the host process's own environment);
- sets `CLAUDE_CODE_SDK_READS_SESSION_STATE=1` unless a variable of that name is present, compared without regard to case, even an empty one;
- deletes `NODE_OPTIONS`;
- deletes `DEBUG`, unless `DEBUG_CLAUDE_AGENT_SDK` is on in that environment, in which case it sets `DEBUG=1`;
- only when **no** `env` option was given: deletes `CLAUDE_CODE_QUESTION_EXTENDED`, `CLAUDE_CODE_QUESTION_OPTIONAL_DESCRIPTIONS` and `CLAUDE_CODE_AGENT_PROGRESS_SUMMARIES`, which it considers its own. Upstream's runner always gives an `env` (the options' or the server's), so for a session these stay.

All of this was also seen in the **oracle** (cases `environment-rules`, `environment-debug-sdk`, `environment-of-the-host`, `sdk-without-an-environment`), except the side effect on the host process and the second and third of the deleted variables, which are **SDK** only.

**What upstream passes as `env`** (**adapter**):

| Variable | Value | Where |
|---|---|---|
| the host environment | minus `CLAUDECODE`, `CLAUDE_CODE_SESSION_ID`, `CLAUDE_CODE_HOST_SESSION_ID`, `CLAUDE_CODE_CHILD_SESSION`, `CLAUDE_CODE_SESSION_ATTENDED`, `CLAUDE_CODE_MESSAGING_SOCKET`, `CLAUDE_CODE_MESSAGING_TOKEN`, `CLAUDE_CODE_EXECPATH`, `CLAUDE_CODE_DESKTOP_APP_VERSION`, `CLAUDE_EFFORT`, `CLAUDE_PID`, `CLAUDE_AGENT_SDK_VERSION`, `ELECTRON_RUN_AS_NODE` | `apps/server/src/provider/Drivers/ClaudeHome.ts:30–110` |
| `CLAUDE_CODE_ENTRYPOINT` | `t3-code` (a wire literal: the CLI reports it to Anthropic) | same |
| `CLAUDE_CONFIG_DIR` | the configured Claude home, when one is set | same |
| `T3CODE_THREAD_ID` | the thread id, over whatever was there | runner `openQuery`, 1772–2385 (env at 1813–1832) |
| `CLAUDE_CODE_TASK_LIST_ID` | the value already there, trimmed; the thread id when that is missing or blank | same |
| the runtime policy's variables | `runtimePolicy.environment`, over the instance environment | `ProviderAdapter.runtimePolicyEnvironment`; a changed set needs a new process |
| `CLAUDE_CODE_ENABLE_CFC` | `1`, when the MCP session has `preview`, the Chrome extension is installed, the account config does not disable it, and neither the environment nor `--chrome`/`--no-chrome` chose | `makeClaudeQueryOptions`, `resolveClaudeInChrome` |
| `T3CODE_CLAUDE_CLI` | a fresh UUID, used to find leftover descendants. Not set when the CLI runs in an agent-scope unit | the runner's spawn hook, 1996–2000 |
| `CLAUDE_CODE_RESUME_INTERRUPTED_TURN` | `1`, when the query is opened with the runner's `resume` flag (the user resumed the thread; passing `--resume` alone does not set it) and the history does not end on a failed request | runner `openQuery` |
| `CLAUDE_CODE_RESUME_REASON` | `user_resume`, under exactly the same condition: the two are set together or not at all | same |
| `MCP_CONNECTION_NONBLOCKING` | `0`, when the options resume a session (`--resume`) and the variable is not already set | the adapter, `claudeQueryEnvironment` (2542–2563), before the runner |
| `CLAUDE_CODE_PROMPT_CACHE_TTL` | `5m` or `1h`, for a subagent thread, when not already set | same |

The probe adds `ENABLE_CLAUDEAI_MCP_SERVERS=false`, `CLAUDE_CODE_AUTO_CONNECT_IDE=0` and `CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL=1`, removes `FORCE_CODE_TERMINAL`, and takes the rest from `providerProbeEnvironment` (`ClaudeProvider.ts:292–300`; **oracle**, case `probe`).

**What the launch script adds** (**oracle**, on Linux, where `/bin/sh` is dash): the shell that upstream's spawner runs first (section 3.5) enters the working directory with `cd`, and so the CLI also finds `PWD` (the working directory) and `OLDPWD` (the server's working directory) in its environment. Neither upstream nor the SDK sets them.

**Captured** (`launch-<n>.json` keeps the variables whose names start with `CLAUDE`, `ANTHROPIC`, `MCP_`, `ENABLE_`, `T3CODE_` or `DISABLE_`): `CLAUDE_AGENT_SDK_VERSION=0.3.321`, `CLAUDE_CODE_ENTRYPOINT=t3-code`, `CLAUDE_CODE_SDK_READS_SESSION_STATE=1`, `CLAUDE_CODE_TASK_LIST_ID`, `CLAUDE_CONFIG_DIR`, `T3CODE_THREAD_ID`, and on resume the three resume variables. Two things in the captured environment are not upstream's: `ENABLE_CLAUDEAI_MCP_SERVERS=false`, which the capture driver sets for every session to keep the account's connectors out of the captures, and `T3CODE_HOME` / `T3CODE_LAN`, which leaked in from the shell the captures were run from.

`CLAUDE_CODE_SDK_READS_SESSION_STATE=1` matters: the SDK sets it, and the CLI then writes the `session_state_changed` frames (section 6.2). What the CLI does without it was not tested.

### 3.4 The process: pipes, closing, exit

- **Pipes.** stdin, stdout and stderr are all pipes (**SDK**). The CLI writes only JSON lines to stdout in this mode (**captured**: no non-JSON stdout line in any capture). The SDK keeps the last 2048 characters of stderr for its error messages, but only when it spawns the CLI itself: under upstream's spawner the SDK's exit error carries no stderr, and upstream keeps its own tail of the same length (`CLAUDE_STDERR_TAIL_LENGTH`, 496) until the CLI's first message.
- **Normal close.** The client closes stdin. The CLI then exits with code 0 after 0.5 to 0.8 s (**captured**, every scenario: `stdin_eof` → `stdout_eof` → `exit`). It can still write lines to stdout between the two (**captured**), so a client must keep reading until stdout ends: one that closes its end of stdout with stdin breaks the pipe under a CLI that is still saving.
- **When the SDK closes stdin by itself.** When the caller's prompt stream ends, the SDK closes stdin at once if the caller gave no callbacks. With `canUseTool`, hooks, an SDK-hosted MCP server, `onElicitation` or `onUserDialog` it waits for the run to end first, so that the CLI's requests can still be answered: for a `result` while the session is not known to be busy, or for `session_state_changed idle` after a `result`, and at most 10 minutes after the `result` (**SDK**).
- **Close while work is still running.** If a background task or subagent is still alive at stdin EOF the CLI keeps running. The SDK waits 2 s after closing stdin, sends SIGTERM, and sends SIGKILL 5 s later (**SDK**). Seen during the study as exit code 143 once; the committed captures all end with code 0.
- **Failure exit.** Non-zero exit makes the SDK raise "Claude Code process exited with code N" (`errorClass: process_exited_nonzero`); death by signal gives `process_killed_by_signal` (**SDK**).
- **Resuming a session that does not exist** (**captured**, `resume-missing`): the CLI never answers `initialize`. It writes one line, a `result` with `subtype:"error_during_execution"`, `is_error:true`, `num_turns:0`, `errors:["No conversation found with session ID: <id>"]` and `startup_failure_reason:"resume_target_not_found"`, writes the same sentence to stderr, and exits with code 1 about 1 s after start.

### 3.5 What upstream's runner does around the SDK

From the adapter (runner `openQuery`, 1772–2385; not all of it is visible on the wire):

1. **MCP servers are not put on argv.** The runner removes `mcpServers` from the options and, after `initialize` has been answered, sends them with `mcp_set_servers` (section 4.4), so the Bearer token of T3's own server never appears in a process listing. The boot wait is 5 minutes, the registration wait 90 s. **Captured** in `mcp-http` with a server of the same shape and name.
2. **It spawns through its own process-group wrapper** (`spawnClaudeProcessGroup`, ~529–592): `/bin/sh -c <watch script> t3-claude <cwd> <command> <args…>`, detached, with two extra pipes (fd 3 is a watchdog whose EOF kills the group, fd 4 gates the `exec` until the pid is registered). The whole group is SIGKILLed on exit. **Not captured**: the captures use the SDK's default spawner. **Oracle**: under it the CLI leads its own process group, the argv is the SDK's unchanged, and the environment is the SDK's plus `T3CODE_CLAUDE_CLI` (which the spawn hook adds, not `openQuery`) and the shell's `PWD` and `OLDPWD` (section 3.3). A working directory the shell cannot enter is exit status 125.
3. **One retry.** When `initialize` is not answered within 5 minutes, or `mcp_set_servers` within 90 s, the runner kills the CLI and opens the query once more; a fresh session gets a new random session id for the retry, a resumed one keeps its id (`open`, 2386–2430). If the retry also times out in `mcp_set_servers` and there are servers besides `t3-code`, a third attempt registers only `t3-code` and reports the others as unavailable.
4. **Raw control requests.** For subtypes that have no SDK method it calls the SDK's private `request` function directly (`sendClaudeControlRequest`, 1017–1036): `rename_session`, `mcp_call`, `list_permission_rules`, `mcp_authenticate`, `mcp_oauth_callback_url`.

---

## 4. The control protocol

### 4.1 Envelope

Three line shapes carry it, in both directions:

```json
{"type":"control_request","request_id":"<id>","request":{"subtype":"<name>", …}}
{"type":"control_response","response":{"subtype":"success","request_id":"<id>","response":{…}}}
{"type":"control_response","response":{"subtype":"error","request_id":"<id>","error":"<text>"}}
{"type":"control_cancel_request","request_id":"<id>"}
```

Types: `sdk.d.ts:5300` (`SDKControlRequest`), `:5351` (`SDKControlResponse`), `:435` and `:406` (success and error bodies), `:4039` (cancel). The full list of request subtypes the types know is the union at `sdk.d.ts:5311`.

Rules, from the SDK's query class (**SDK**, search `sdk.mjs` for `Unsupported control request subtype`) and the captures:

- **Request ids.** The SDK's are `Math.random().toString(36).substring(2,15)`, about 11 lowercase alphanumerics (**captured**, e.g. `h2fuw9ude16`). The CLI's are UUIDs (**captured**). Any unique string should do for talia's own requests. talia-claude's ids are 13 characters of the same alphabet, and CLI 2.1.337 answered them in one real run; other formats were not tested.
- **Key order.** The SDK writes `request_id` before `type` (**captured**). The CLI writes `type` first. Order does not matter to either parser as far as observed.
- **Matching.** A response is matched to its request by `response.request_id` only. The SDK keeps a response whose id it does not know yet, for a request registered later (**SDK**); talia-claude registers a request before writing it and drops such a response. A successful response may omit `response` entirely when there is nothing to return (**captured**: `rename_session`, `apply_flag_settings`), or carry `{}` (**captured**: `stop_task`).
- **Extra envelope fields.** A CLI response may carry `pending_permission_requests`, `pending_user_dialog_requests` and `pending_elicitation_requests` beside `response` (`sdk.d.ts:435`). **Captured** on the `initialize` response, both empty arrays. They hold requests that were waiting when a client attached; upstream does not read them.
- **No timeout.** The SDK's `request()` waits for ever. Upstream adds its own deadlines (note 07, trap 2: 5 min initialize, 90 s `setMcpServers`, 10 s interrupt, 5 s `backgroundTasks`, 2 s context usage).
- **Errors.** An `error` response rejects the caller with `Error(<error text>)`. **Captured** error texts are in section 4.4.
- **Cancellation.** If the caller of an outgoing request aborts, the SDK writes `control_cancel_request` with that id. For an incoming request, a `control_cancel_request` from the CLI aborts the `signal` given to the callback (`canUseTool` and hooks receive it). **Not captured** in either direction; see section 8. The answer of a cancelled callback is still written (**SDK**).
- **Duplicates.** An incoming `control_request` whose id is already being handled is ignored (**SDK**).
- **Unknown subtypes.** The SDK answers an incoming request it does not know with an `error` response, "Unsupported control request subtype: <name>" (**SDK**). talia should do the same; staying silent would leave the CLI waiting.
- **No reply.** A handler that returns nothing sends no response at all; the SDK does this for `request_user_dialog` when no handler is registered, and for the four subtypes meant for the host of a remote session: `remote_tool_call`, `remote_plumbing_call`, `remote_tools_probe`, `remote_tools_reannounce` (**SDK**).
- **Requests without a callback.** The SDK answers `can_use_tool` with the error "canUseTool callback is not provided.", a `hook_callback` for an id it did not register with "No hook callback found for ID: <id>", an `mcp_message` for a server it does not host with "SDK MCP server not found: <name>", and `elicitation` with success `{action:"decline"}` (**SDK**).
- **`flush`.** The CLI's `mcp_message` request carried a top-level `"flush":true` beside `request_id` (**captured**, `sdk-mcp`). Its meaning is not documented in the types.

### 4.2 Ordering at start

**Captured** in every scenario:

1. The client writes `initialize`.
2. The client may write the first `user` line straight away. In most captures both lines are written within 1 ms of each other and the response arrives 0.6 to 1 s later.
3. The CLI writes `system/session_title_changed` (if a title was sent), then the `initialize` response, then starts the turn.

The SDK queues prompts and other requests only until `initialize` has been *written*, not until it is answered (**SDK**). Upstream's runner does wait for the answer before `mcp_set_servers` and `rename_session`, because it awaits `initializationResult()`.

### 4.3 `initialize`

`>>` **captured** (every scenario; this is `plain`):

```json
{"request_id":"h2fuw9ude16","type":"control_request","request":{
  "subtype":"initialize",
  "hooks":{"Stop":[{"hookCallbackIds":["hook_0"]}]},
  "appendSystemPrompt":"This session is a protocol capture. Follow each instruction literally and briefly.",
  "title":"wire capture",
  "promptSuggestions":false,
  "supportedDialogKinds":["resume_return"]}}
```

Fields the SDK can put in it (**SDK**, `buildInitializeRequest`): `hooks`, `sdkMcpServers`, `sdkMcpServerConfigs`, `sdkMcpServerManifests`, `jsonSchema`, `systemPrompt`, `appendSystemPrompt`, `planModeInstructions`, `systemPromptSnapshot`, `appendSubagentSystemPrompt`, `toolAliases`, `codeRunningMcpTools`, `excludeDynamicSections`, `agents`, `title`, `skills`, `webSearchIsolationExemptMcpServers`, `promptSuggestions`, `agentProgressSummaries`, `forwardSubagentText`, `supportedDialogKinds`, `perTaskStopAffordance`, `rapidFollowupPreempt`, `forwardNestedSubagentToolCalls`, `workspaceTrust`, `plugins`. Unset ones are omitted, with one exception: with no `systemPrompt` option at all the SDK sends `"systemPrompt":[""]` (**oracle**, case `probe`: the probe's whole request is `{"subtype":"initialize","systemPrompt":[""]}`), and a plain string becomes `"systemPrompt":["<string>"]`. Those upstream's options cause:

| Field | From | Notes |
|---|---|---|
| `appendSystemPrompt` | `systemPrompt: {type:"preset", preset:"claude_code", append}` | The preset itself sends nothing. This overrides any `--append-system-prompt` on argv (note 07, trap 8) |
| `title` | `title` | The CLI answers with `system/session_title_changed` |
| `hooks` | `hooks` | `{<Event>: [{matcher?, hookCallbackIds: ["hook_N"], timeout?, onFailure?}]}`. Ids are `hook_0`, `hook_1`, … numbered in registration order across all events. Upstream registers `Stop` always and `SubagentStart` when browser or device tools are on |
| `promptSuggestions` | `promptSuggestions` | True only when the setting is on and the turn that opens the process is a person's own from web or mobile (`canSuggestPrompt`, `packages/provider-core/src/server/promptSuggestion.ts`). An idle process whose value differs is replaced |
| `supportedDialogKinds` | `supportedDialogKinds: ["resume_return"]` | Tells the CLI which `request_user_dialog` kinds the client can show |
| `sdkMcpServers`, `sdkMcpServerManifests` | an SDK-hosted MCP server | Upstream has none. **Captured** in `sdk-mcp`: `"sdkMcpServers":["capture"]` and a manifest holding the server's MCP `initialize` result and `tools/list` result, so the CLI need not ask for them |

`<<` the response (**captured**), 0.6 to 1 s later. `response` holds: `commands` (`{name, description, argumentHint, descriptionEnding}`), `agents`, `output_style`, `available_output_styles`, `user_output_styles_dir`, `models` (`{value, resolvedModel, displayName, description, supportsEffort, supportedEffortLevels, supportsAdaptiveThinking, supportsFastMode, supportsAutoMode, supportsThinkingOff, overflow?}`), `account` (`{email, organization, subscriptionType, apiProvider, …}`), `capabilities`, `claude_code_version`, `current_permission_mode`, `session_state`, `pid`, `fast_mode_state`, `hooks_applied`, `hook_on_failure_supported`, `sandbox_enabled`, and about a dozen more flags (full list in `captures/INVENTORY.md`). With SDK-hosted servers it also has `sdk_mcp_manifests_parked`. Upstream reads `account`, `commands` and `models` (note 07, section 2.2).

### 4.4 Requests the client sends

All **captured** unless marked. "Upstream name" is the entry in upstream's protocol log and recordings.

| `subtype` | Request fields | Success `response` | Upstream name | Observed behaviour |
|---|---|---|---|---|
| `initialize` | section 4.3 | section 4.3 | part of `query.open` | |
| `interrupt` | none (`cancel_queued?: boolean`, **SDK**, not sent by upstream) | `{still_queued: []}`: uuids of prompts still queued | `query.interrupt` | Answered in 5 to 10 ms, **before** the turn's closing frames (section 6.5). Capture `interrupt` |
| `set_model` | `model` | `{model}` | `query.set_model` | Took 2.06 s. Just before the response the CLI writes a replayed `user` frame `<local-command-stdout>Set model to \`<id>\`</local-command-stdout>` with `isReplay:true` and `local_command_run:{command:"model", args:"<id>"}`. Capture `model-and-mode` |
| `apply_flag_settings` | `settings: {effortLevel, fastMode, ultracode}` (nulls allowed) | none | `query.apply_flag_settings` | 23 ms. Capture `model-and-mode`. With background compaction on, also `{precomputeCompactionEnabled:false}` |
| `set_permission_mode` | `mode` | `{mode}` | `query.set_permission_mode` | 3 to 7 ms, followed by `system/status {status:null, permissionMode}`. Capture `model-and-mode` (`acceptEdits`, `plan`, `bypassPermissions`) |
| `rename_session` | `title`, `source:"host"` | none | `query.rename_session` | Followed by `system/session_title_changed`. Capture `plain`. The SDK's own `renameSession` method also sends `session_id` (**SDK**); upstream's raw request does not |
| `stop_task` | `task_id` | `{}` | `query.stop_task` | Section 6.7. An unknown task id also returns success. Capture `background-control` |
| `background_tasks` | `tool_use_id` | `{backgrounded: true}` | `query.background_tasks` | Moves a running foreground tool to the background, section 6.7. Capture `background-control` |
| `mcp_set_servers` | `servers: {<name>: {type:"http", url, headers, timeout}}` | `{added: [..], removed: [..], errors: {}}` | none (inside the runner) | 150 ms to connect one local HTTP server. It replaces the whole dynamic set: `servers:{}` removed the server. Capture `mcp-http` |
| `mcp_status` | none | `{mcpServers: [{name, status, serverInfo?, error?, config, transport, scope, source, tools?}]}` | none | `status` seen: `connected`, `failed`, `pending`. Captures `plain`, `sdk-mcp`, `mcp-http` |
| `mcp_reconnect` | `serverName` | none | none | Captured only as an error (the test server accepts one session): `Error POSTing to endpoint: …` |
| `mcp_read_resource` | `serverName`, `uri` | not captured | none | Captured only as an error: `MCP server t3-code is not connected (status: failed)` |
| `mcp_call` | `tool`, `arguments`, `result_not_for_model: true` | `{content: [..]}`: the MCP tool result | none | Runs an MCP tool for the client without the model. Capture `mcp-http` |
| `mcp_authenticate` | `serverName` | `{authUrl, requiresUserAction}` (**adapter**) | none | Captured only as an error: `SDK auth failed: Dynamic Client Registration rejected (HTTP 401):` |
| `mcp_oauth_callback_url` | `serverName`, `callbackUrl` | **not captured** | none | Needs a real OAuth flow |
| `list_permission_rules` | none | `{state: {rules: [], workspaceDirectories: [], originalCwd, managedOnly, fileReach}}` | none | Capture `permission`. Upstream reads `state.rules[].{behavior, rule, notInEffect}` and `state.errors` (**adapter**) |
| `get_context_usage` | `detail: "summary"` | `{categories, totalTokens, maxTokens, rawMaxTokens, percentage, model, autoCompactThreshold, isAutoCompactEnabled, apiUsage, …}` | none | 36 ms. Only with `backgroundCompactionEnabled`, once per turn at its first usage, 15 s deadline; upstream reads `isAutoCompactEnabled` and `autoCompactThreshold`. Capture `plain` |
| `get_usage` | `skip_behaviors: true` | `{session, subscription_type, rate_limits_available, rate_limits, behaviors}` | none | 340 ms. Probe only. Capture `probe` |
| `get_settings` | none | `{effective, sources, applied, served_settings_state, remote_control_policy_lock_reason}` | none | The probe; and, with background compaction on, once per live process before and after `apply_flag_settings` (5 s). Capture `probe` |

Other subtypes the SDK can send and upstream does not use (**SDK**, not captured): `set_max_thinking_tokens`, `mcp_toggle`, `rewind_files`, `cancel_async_message`, `seed_read_state`, `reload_plugins`, `reload_skills`, `reload_output_styles`, `get_task_output`, `update_settings`, and the rest of the union at `sdk.d.ts:5311`.

### 4.5 Requests the CLI sends

| `subtype` | Request fields | The client's `response` | When |
|---|---|---|---|
| `can_use_tool` | `tool_name`, `display_name`, `input`, `description`, `permission_suggestions`, `tool_use_id`, `requires_user_interaction?`; also possible (`sdk.d.ts:5084`): `blocked_path`, `decision_reason`, `decision_reason_type`, `title`, `agent_id`, `mcp_server`, `matched_ask_rule`, … | a permission result, see below | A tool needs a decision. **Captured**: `permission`, `ask-user`, `plan` |
| `hook_callback` | `callback_id` (`hook_N` from `initialize`), `input` (the hook input), `tool_use_id` | the hook's output object; `{}` for nothing | A registered hook fires. **Captured** for `Stop` in every turn and for `SubagentStart` (`subagent`) |
| `mcp_message` | `server_name`, `message` (one JSON-RPC message) | `{mcp_response: <JSON-RPC reply>}` | The CLI talks to an SDK-hosted MCP server. **Captured**: `sdk-mcp`. Upstream has no such server |
| `elicitation` | `mcp_server_name`, `message`, `mode` (`form` or `url`), `requested_schema`, `property_order`; also `url`, `elicitation_id`, `title`, `display_name`, `description` (`sdk.d.ts:4050`) | `{action: "accept"|"decline"|"cancel", content?}` | An MCP server asks the user for input. **Captured**: `mcp-http` |
| `request_user_dialog` | `dialog_kind`, `payload`, `tool_use_id?` (`sdk.d.ts:5335`) | the dialog's result | The CLI wants a dialog of a kind listed in `supportedDialogKinds`. **Not captured** |

The SDK also handles `oauth_token_refresh`, `host_auth_token_refresh`, `remote_control_work_secret` and `ui_*` requests (**SDK**); none applies to how upstream runs the CLI and none was seen. Without their callbacks, which upstream does not pass, the first three are answered with the errors "getOAuthToken callback is not provided.", "getHostAuthToken callback is not provided." and "refreshWorkSecret callback is not provided.".

**`can_use_tool` in full** (**captured**, `permission`):

```json
<< {"type":"control_request","request_id":"<uuid>","request":{"subtype":"can_use_tool",
     "tool_name":"Write","display_name":"Write",
     "input":{"file_path":"/work/permission/a.txt","content":"ok\n"},
     "description":"a.txt",
     "permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}],
     "tool_use_id":"toolu_0011"}}
>> {"type":"control_response","response":{"subtype":"success","request_id":"<uuid>","response":{
     "behavior":"allow","updatedInput":{"file_path":"/work/permission/a.txt","content":"ok\n"},
     "toolUseID":"toolu_0011","decisionClassification":"user_temporary"}}}
```

The SDK adds `toolUseID` (the request's `tool_use_id`) to whatever object the callback returns; a `toolUseID` the callback already put there keeps its place among the keys and gets the request's value. The four answers upstream gives, all **captured**, and what the CLI did next:

| Answer | Response body | What follows |
|---|---|---|
| allow once | `{behavior:"allow", updatedInput, toolUseID, decisionClassification:"user_temporary"}` | The tool runs. Its `tool_result` frame has `tool_result_meta:[{id, permission_decision:{decision:"accept", source:"user_temporary"}}]` |
| allow for the session | the same with `updatedPermissions: <the request's permission_suggestions>` and `decisionClassification:"user_permanent"` | `system/status {status:null, permissionMode:"acceptEdits"}`, then the tool runs. Later edits are not asked about |
| deny | `{behavior:"deny", message:"User declined tool execution.", toolUseID, decisionClassification:"user_reject"}` | A `tool_result` with `is_error:true` and the message as content; the model continues and the turn ends normally with `result success` |
| deny and stop | the same with `interrupt:true` | A `tool_result` saying the user does not want to proceed, a `user` text frame `[Request interrupted by user for tool use]`, `result error_during_execution`, `command_lifecycle cancelled` |

Around every `can_use_tool` the CLI writes `session_state_changed "requires_action"` just before the request and `"running"` after the response.

Two tools reach `can_use_tool` even in `bypassPermissions` mode, with `requires_user_interaction:true` and no `permission_suggestions` (**captured**):

- **AskUserQuestion** (`ask-user`). `input.questions` holds the questions. The answer is `{behavior:"allow", updatedInput:{questions, answers:{"<question text>":"<chosen label>"}}, toolUseID}`. The tool result is then `Your questions have been answered: "Tea or coffee?"="Tea". …`.
- **ExitPlanMode** (`plan`, permission mode `plan`). `input` has `plan` and `planFilePath`. Upstream answers `{behavior:"deny", message:"The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request in a later turn."}`; it arrives as an error `tool_result` and the turn ends normally. The `result` frame lists it under `permission_denials`.

For all other tools in `bypassPermissions` mode the callback is never consulted (**captured**: `background-control` ran Bash with no request; the tool result is stamped `permission_decision:{decision:"accept", source:"config", reason_type:"mode"}`).

**`hook_callback` in full** (**captured**):

```json
<< {"type":"control_request","request_id":"<uuid>","request":{"subtype":"hook_callback","callback_id":"hook_0",
     "input":{"session_id":"…","transcript_path":"…/projects/-work-plain/<session>.jsonl","cwd":"/work/plain",
              "scratchpad_dir":"…","prompt_id":"<uuid>","permission_mode":"bypassPermissions","effort":{"level":"medium"},
              "hook_event_name":"Stop","stop_hook_active":false,"last_assistant_message":"ok",
              "background_tasks":[],"session_crons":[]},
     "tool_use_id":"<uuid>"}}
>> {"type":"control_response","response":{"subtype":"success","request_id":"<uuid>","response":{}}}
```

The `Stop` hook fires once per turn that ends normally, after the last assistant message and **before** the `result` frame. In every capture the `result` follows the client's response, which was written 1 to 3 ms after the request, so how long the CLI would wait was not measured. The hook also fires for turns the CLI starts by itself. It does not fire for an interrupted turn or for `/compact`. For `SubagentStart` the input has `agent_id` and `agent_type` in place of the Stop fields, and upstream's reply is `{hookSpecificOutput:{hookEventName:"SubagentStart", additionalContext:"…"}}`. Upstream's `Stop` reply is `{}` or `{continue:false}` (**adapter**; only `{}` was captured). At the pin upstream also reads the input's `session_crons` (note 08).

---

## 5. Other lines the client writes

Only one: the user prompt.

```json
{"type":"user","message":{"role":"user","content":"Reply with the word ok and nothing else."},"parent_tool_use_id":null,"uuid":"<uuid>"}
```

- The SDK writes the object the caller offered, unchanged; it adds no `session_id` (**captured**).
- `message.content` is a string or a list of content blocks, as in the Messages API (`sdk.d.ts:6694`).
- `uuid` is optional. When present the CLI reports the prompt's progress with `command_lifecycle` frames keyed by it and echoes it in `user_message_uuids` fields. Upstream sends it on current versions; 16 of the 59 recorded prompts have one.
- `priority` is optional: `"now"`, `"next"` or `"later"`. Upstream sends `"next"` for steers (section 6.5).
- `client_composed: true` stops the CLI treating a `/…` prompt as a command. Upstream sets it only on a steer matching `^/[^\s/]*/` (**adapter**; not captured).
- There is no "end of turn" marker from the client. The process stays up between turns and takes the next `user` line whenever it comes.

The SDK writes nothing else to stdin: only `user` lines, `control_request`, `control_response` and `control_cancel_request` (**SDK**; **captured** for the first three).

---

## 6. Lines the CLI writes

`captures/INVENTORY.md` lists every kind seen with all its field names. This section says what they mean and in what order they come.

### 6.1 Order of one plain turn

**Captured** (`plain`); times in ms from the prompt:

| # | Line | Notes |
|---|---|---|
| 1 | `system/session_state_changed {state:"running", sdk_host_only:true}` | +50. The SDK consumes this and does not hand it to its caller, so it never reaches upstream or the recordings |
| 2 | `command_lifecycle {command_uuid:<prompt uuid>, state:"queued"}` | Only when the prompt had a `uuid` |
| 3 | `command_lifecycle {…, state:"started"}` | |
| 4 | `system/init` | +165. Written at the start of **every** turn, not once per process. Carries `user_message_uuids` |
| 5 | `system/status {status:"requesting", user_message_uuids:[…]}` | Before each model request, so it repeats after every tool result |
| 6 | `stream_event` `message_start` | First byte from the model |
| 7 | `stream_event` `content_block_start`, `content_block_delta`…, interleaved with `system/thinking_tokens` while thinking | |
| 8 | `assistant` | One per content block, carrying only that block. It arrives **before** that block's `content_block_stop` |
| 9 | `stream_event` `content_block_stop`, then `message_delta`, `message_stop` | |
| 10 | `rate_limit_event` | Not every turn: in most captures once per process, after the first model reply |
| 11 | `control_request hook_callback` (Stop) and the client's response | Section 4.5 |
| 12 | `result` | The turn's summary. This is what ends a turn for the client |
| 13 | `command_lifecycle {…, state:"completed"}` | **After** `result` |
| 14 | `system/session_state_changed {state:"idle"}` | |

A turn with tool calls repeats 5 to 9 for each model request, with a `user` frame holding the `tool_result` between them. Many frames carry `written_at` (an ISO time) and all carry `session_id` and their own `uuid`.

### 6.2 The frame kinds

| `type` / `subtype` | Main fields | Meaning |
|---|---|---|
| `system` / `init` | `cwd`, `session_id`, `tools`, `mcp_servers`, `model`, `permissionMode`, `slash_commands`, `apiKeySource`, `claude_code_version`, `output_style`, `agents`, `skills`, `plugins`, `capabilities`, `user_message_uuids`, … | Start of a turn. `capabilities` is a list of protocol feature names such as `interrupt_receipt_v1`, `msg_lifecycle_v1`, `mcp_read_resource_v1` |
| `system` / `status` | `status` (`"requesting"`, `"compacting"` or `null`), optional `user_message_uuids`, `permissionMode`, `compact_result` | Activity changes; also announces a permission-mode change (`status:null` plus `permissionMode`) |
| `system` / `session_state_changed` | `state` (`idle`, `running`, `requires_action`), `sdk_host_only:true` | Not delivered by the SDK to its caller when `sdk_host_only` is `true`, which it is on every one the CLI wrote in the captures (**captured**: absent from every `driver.ndjson`). The SDK's rule is that flag, not the frame kind: one without it would be delivered (**SDK**). talia may use it, but upstream's logic cannot depend on it |
| `system` / `session_title_changed` | `title` | After `initialize` with a title and after `rename_session`. Not in the recordings |
| `system` / `thinking_tokens` | `estimated_tokens`, `estimated_tokens_delta`, `user_message_uuid` | Progress of a thinking block |
| `system` / `hook_started`, `hook_response` | `hook_id`, `hook_name` (`SessionStart:startup`), `hook_event`; the response adds `output`, `stdout`, `stderr`, `exit_code`, `outcome` | A command hook from settings ran. For `SessionStart` they are written whether or not `--include-hook-events` is given (**captured**, `session-hook`, both processes; `sdk.d.ts:1940` says the same), before the `initialize` response |
| `system` / `task_started` | `task_id`, `run_id`, `tool_use_id`, `description`, `task_type` (`local_bash`, `local_agent`), `is_backgrounded`; for agents `subagent_type`, `prompt`, `spawn_depth` | A shell command or subagent became a tracked task |
| `system` / `task_progress` | `task_id`, `run_id`, `tool_use_id`, `description`, `subagent_type`, `last_tool_name`, `usage:{total_tokens, tool_uses, duration_ms}` | A subagent used a tool |
| `system` / `task_updated` | `task_id`, `run_id`, `patch` (`{status, end_time}` or `{is_backgrounded:true}`) | A task changed. `status` seen: `completed`, `killed` |
| `system` / `task_notification` | `task_id`, `run_id`, `tool_use_id`, `status` (`completed`, `stopped`), `output_file`, `summary`, `duration_ms` or `usage`, `summary_is_report?` | A task ended |
| `system` / `background_tasks_changed` | `tasks: [{task_id, run_id, task_type, description, start_time, subagent_type?}]` | The full list of running background tasks, written whenever it changes |
| `system` / `compact_boundary` | `compact_metadata:{trigger, pre_tokens, post_tokens, cumulative_dropped_tokens, duration_ms}`, `logical_parent_uuid` | History was compacted |
| `stream_event` | `event` (a Messages API streaming event), `parent_tool_use_id`, `api_message_id`; on `message_start` also `ttft_ms`, `user_message_uuid(s)` | Present because of `--include-partial-messages` |
| `assistant` | `message` (a Messages API message with one content block), `parent_tool_use_id`, `request_id`, `timestamp`; the first of a request also `user_message_uuid(s)`; `aborted` when cut by an interrupt; `agent_id`, `subagent_type`, `task_description` inside a subagent | A finished content block |
| `user` | `message`, `parent_tool_use_id`, `timestamp`, and one of: `tool_use_result` + `tool_result_meta` (a tool result), `isReplay` + `local_command_run` (output of a built-in command), `isSynthetic` (compaction summary); subagent fields as for `assistant` | Everything the model receives that the client did not type |
| `rate_limit_event` | `rate_limit_info:{status, resetsAt, rateLimitType, overageStatus, isUsingOverage, unifiedWindows, …}` | Account limit state |
| `command_lifecycle` | `command_uuid`, `state` (`queued`, `started`, `completed`, `cancelled`), `idle?` | Progress of a prompt that had a `uuid`. It has no type of its own in `sdk.d.ts` and the string does not occur in `sdk.mjs`; the SDK passes it through as an unknown message |
| `result` | `subtype` (`success`, `error_during_execution`), `is_error`, `result`, `stop_reason`, `terminal_reason`, `num_turns`, `duration_ms`, `duration_api_ms`, `total_cost_usd`, `usage`, `modelUsage`, `permission_denials`, `user_message_uuid(s)`, `result_index`, `queued_turn_count`, `origin?`, `local_command?`, `errors?`, … | End of a turn |

The types list more kinds that were not seen (`sdk.d.ts:5672`): `api_retry`, `commands_changed`, `hook_progress`, `tool_progress`, `auth_status`, `notification`, `files_persisted`, `tool_use_summary`, `memory_recall`, `permission_denied`, `prompt_suggestion`, `model_refusal_*`, `worker_shutting_down`, `conversation_reset`, `session_writes_lost`, and `keep_alive` (ignored by the SDK). Two of these are in the recordings; see section 7.2.

### 6.3 A tool call

**Captured** (`steer`, `interrupt`): the `assistant` frame with the `tool_use` block, the block's closing stream events, then for a Bash call `system/task_started` (`task_type:"local_bash"`, `is_backgrounded:false`) — but only about 3 s after the tool started, so a short command produces neither `task_started` nor `task_notification`. When the command ends: `system/task_notification {status:"completed"}`, then the `user` frame with the `tool_result`, then `system/status requesting` for the next model request.

CLI 2.1.337 refuses a bare `sleep N` in Bash ("Blocked: standalone sleep …"); the scenarios use a loop of short sleeps for long commands. Upstream's older recordings use `sleep 30` directly.

### 6.4 Interrupt

**Captured** (`interrupt`).

During a tool:

```
>> control_request interrupt
<< control_response success {still_queued: []}                      (+10 ms)
<< system/task_notification {status:"stopped"}
<< user  tool_result is_error, "The user doesn't want to proceed with this tool use. …"
<< user  text "[Request interrupted by user for tool use]"
<< result subtype:"error_during_execution", stop_reason:"tool_use"
<< command_lifecycle {state:"cancelled", idle:true}
<< system/session_state_changed idle
```

During streamed text: the response comes first again, then a final `assistant` frame holding the text so far with `aborted` set, a `user` text frame `[Request interrupted by user]`, and `result error_during_execution` with `stop_reason:null`. There is no Stop hook callback on an interrupted turn.

The process stays alive and the next `user` line starts a normal turn. Upstream's own interrupt goes further: it interrupts and then closes the session (note 07, trap 17).

### 6.5 A second prompt while a turn runs

**Captured** (`steer`).

- **With `priority:"next"`** (a steer), sent while a foreground Bash was running: `command_lifecycle queued` for it at once; nothing else until the tool finished; then `command_lifecycle started` for the steer, and `system/status requesting` listing **both** prompt uuids. The model answered both in one message. `command_lifecycle completed` for the steer came just *before* the single `result`, the first prompt's `completed` after it. The `result` has both uuids in `user_message_uuids`. No second `system/init`.
- **Without `priority`**, sent while text was streaming: `command_lifecycle queued` at once. After the running turn's `result` and `completed`, the queued prompt got `started`, its own `system/init`, and its own `result`. It is a separate turn.

A steer is held behind a running foreground tool (note 07, trap 6). Upstream writes the steer at once, then sends `background_tasks` for each foreground `Bash`, `PowerShell`, `Task` call or root subagent once it is 3 s old, again every second for up to 15 s while the answer is `backgrounded:false` (note 07, section 3.5).

### 6.6 Background work and turns the CLI starts by itself

**Captured** (`background-wake`). A Bash call with `run_in_background:true`:

```
<< assistant tool_use Bash {run_in_background:true}
<< system/background_tasks_changed {tasks:[{task_id, run_id, task_type:"local_bash", description, start_time}]}
<< system/task_started {is_backgrounded:true}
<< user tool_result "Command running in background with ID: <task_id>. Output is being written to: …"
   … the turn finishes normally: assistant, Stop hook, result, command_lifecycle completed, idle …

   8 s later, with no input from the client:
<< system/task_updated {patch:{status:"completed", end_time}}
<< system/task_notification {status:"completed", output_file, summary:"Background command \"…\" completed (exit code 0)"}
<< system/background_tasks_changed {tasks:[]}
<< system/session_state_changed running
<< system/init                               (no user_message_uuids)
<< system/status {status:"requesting"}       (no user_message_uuids)
<< stream_event … assistant "woke" …
<< control_request hook_callback (Stop)      >> response
<< result  origin:{kind:"task-notification", producer:"session-task", runId}, num_turns:1, result_index:1
<< system/session_state_changed idle
```

How to recognise a turn the CLI started by itself: there is **no `command_lifecycle`**, `system/init` and `status` have no `user_message_uuids`, and the `result` has `origin.kind:"task-notification"` and no `user_message_uuid`. The notification text the model saw is not written to stdout as a `user` frame.

**Monitor** (**captured**, `monitor-wake`). The Monitor tool also registers a `local_bash` background task. Each event it emits starts such a turn with **no** `task_notification` before it; the `result`'s `origin` then has no `runId`. When the monitored command ends, `task_updated`, `task_notification` (`summary:"Monitor \"…\" stream ended"`) and the empty task list come first and the turn's `origin` has the `runId`. In the capture the second event and the end of the stream arrived together and produced one turn, not two.

### 6.7 `background_tasks` and `stop_task`

**Captured** (`background-control`).

`background_tasks {tool_use_id}` on a running foreground Bash: `system/background_tasks_changed` (the task now listed), `system/task_updated {patch:{is_backgrounded:true}}`, then the success response `{backgrounded:true}`, and about 1 s later the tool's result: `Command was manually backgrounded by user with ID: <task_id>. …`. The turn then continues.

`stop_task {task_id}` on that background task while idle: `system/task_updated {patch:{status:"killed", end_time}}`, `system/task_notification {status:"stopped"}`, `system/background_tasks_changed {tasks:[]}`, then the response `{}`. The session did **not** start a turn of its own in the 30 s that followed.

### 6.8 Subagents

**Captured** (`subagent`).

Foreground (`run_in_background:false`):

```
<< assistant tool_use Agent {description, subagent_type, prompt, run_in_background:false}
<< system/task_started {task_type:"local_agent", subagent_type, prompt, spawn_depth:1, is_backgrounded:false}
<< control_request hook_callback SubagentStart {agent_id, agent_type}     >> response {hookSpecificOutput}
<< user      (the subagent's prompt)  parent_tool_use_id:<Agent tool_use id>, agent_id, subagent_type, task_description
<< system/task_progress {last_tool_name:"Bash", usage}
<< assistant (the subagent's tool_use) parent_tool_use_id:<Agent tool_use id>, agent_id, …
<< user      (its tool_result)         parent_tool_use_id:<Agent tool_use id>, agent_id, …
<< system/task_updated {patch:{status:"completed"}}
<< system/task_notification {status:"completed", summary:"ok", usage}
<< user tool_result for the Agent call: "[Subagent hand-back] … The report follows:\n  ok\nagentId: … <usage>…</usage>"
```

Everything a subagent says or does is marked by `parent_tool_use_id` equal to the id of the `Agent` tool call that started it, plus `agent_id` (equal to the task id). In the captures a subagent's `task_id` is 17 hex characters and a shell task's is 9 characters starting with `b`.

Background (`run_in_background:true`): the Agent call's `tool_result` comes back at once (`Async agent launched successfully. …`), preceded by `background_tasks_changed` and `task_started {is_backgrounded:true}`. The root turn ends. The subagent's frames then arrive while the session is idle, its end is reported by `task_updated`, `task_notification` (with `summary_is_report:true`) and an empty task list, and the root starts a turn of its own as in section 6.6. When the model leaves `run_in_background` unset, CLI 2.1.337 ran the subagent in the background; this was seen during the study and is not in the committed capture.

### 6.9 Resume, trimmed resume, fork

**Captured** (`resume`, four processes).

- **Resume.** `--resume=<id>` and no `--session-id`. The `initialize` response and the first `system/init` come as usual with the same `session_id`; old messages are **not** replayed on stdout. The model had the earlier turns ("pineapple, walnut").
- **Trimmed resume.** With `--resume-session-at=<uuid of an assistant message>` the model had only the history up to that message ("pineapple"). The session id stays the same.
- **Fork.** Upstream does not use `--fork-session`. It calls the SDK's `forkSession(sessionId, {upToMessageId, dir})`, which copies the transcript file under a new session id and gives every message a new uuid, with no CLI process involved (**captured** in `resume/driver.ndjson` as `session.fork`: 13 ms, new id returned, message uuids differ from the source's). The new session is then opened with a plain `--resume=<new id>`. talia must reimplement that file operation; [note 26](26-claude-transcript-files.md) studies it and the other transcript reads.

### 6.10 Compaction

**Captured** (`compact`): the prompt `/compact` as an ordinary `user` line.

```
<< command_lifecycle queued, started
<< system/status {status:"compacting"}
<< system/status {status:null, compact_result:"success"}          (5.4 s later)
<< system/init
<< system/compact_boundary {compact_metadata:{trigger:"manual", pre_tokens, post_tokens, …}, logical_parent_uuid}
<< user  "This session is being continued from a previous conversation …"   isSynthetic:true, isReplay:false
<< user  "<local-command-stdout>Compacted </local-command-stdout>"          isReplay:true, local_command_run:{command:"compact"}
<< result subtype:"success", result:"", num_turns:0, local_command:"compact", user_message_uuids:[<prompt uuid>]
```

There are no `assistant` frames, no `status requesting` and no Stop hook in this turn.

---

## 7. What each entry of the recordings stands for

The recordings (`verifier/expected/claudeAgent/*.json`, `transcript.entries`) were made at the boundary between upstream's adapter and the SDK. Counts are over the 37 files. With the two under `extra/` the answer key has 39 Claude recordings: 44 `query.open`, 61 `prompt.offer`, 4 `query.interrupt`, 4 permission pairs, 44 `runtime_exit` and 2544 CLI frames. In every one a query is closed (`runtime_exit`) before the next is opened.

### 7.1 `expect_outbound`: what the adapter did

| Entry `frame.type` | Count | On the wire |
|---|---|---|
| `query.open` | 42 | Spawn the CLI (section 3) and write `initialize` (section 4.3). `frame.options` is a reduced copy of the SDK options: only `model`, `tools`, `permissionMode`, `allowDangerouslySkipPermissions`, `allowedTools`, `sessionId` or `resume`, `resumeSessionAt` and `settings` are recorded. The options that are always the same (`includePartialMessages`, `thinking`, `canUseTool`, `hooks`, `systemPrompt`, `additionalDirectories`, `cwd`, `env`) are not in the recording but are part of the real launch. In the real runner, `mcp_set_servers` follows once `initialize` is answered |
| `prompt.offer` | 59 | One stdin line: `frame.message` exactly as recorded (`type`, `message`, `parent_tool_use_id`, and `uuid` in 16 of them, `priority` in 1) |
| `query.interrupt` | 4 | `control_request {subtype:"interrupt"}`; reply `{still_queued}` |
| `permission.response` | 4 | The `control_response` (success) to the pending `can_use_tool` request; `frame.result` is the `response` body (`behavior`, `message` or `updatedInput`, `toolUseID`, `decisionClassification`) |

The rest of the vocabulary, in upstream's testkit and protocol log but in none of the 37. The last two rows do occur in upstream's own fixture transcripts (`apps/server/testkit/fixtures/*/claude_transcript.ndjson`, 42 files): 5 `session.fork` pairs, each between two queries, and 1 `subagent.lookup` pair, inside a query (`claude_subagent_resume_after_restart`).

| Entry | On the wire |
|---|---|
| `query.set_model` | `control_request set_model {model}` |
| `query.apply_flag_settings` | `control_request apply_flag_settings {settings}` |
| `query.set_permission_mode` | `control_request set_permission_mode {mode}` |
| `query.stop_task` | `control_request stop_task {task_id}` |
| `query.background_tasks` | `control_request background_tasks {tool_use_id}` |
| `query.rename_session` | `control_request rename_session {title, source:"host"}` |
| `query.close` | Close stdin, wait for exit, kill the group (section 3.4) |
| `session.fork` / `session.forked` | No CLI traffic. A transcript file copy (section 6.9) |
| `subagent.lookup` / `subagent.found` | No CLI traffic. A read of the subagent's transcript file |

### 7.2 `emit_inbound`: what the adapter received

Every inbound frame except one is a stdout line, parsed and handed over unchanged by the SDK.

| Entry `frame.type` (`subtype`) | Count | On the wire |
|---|---|---|
| `stream_event` | 1330 | The same stdout line |
| `assistant` | 177 | The same |
| `user` | 58 | The same |
| `result` (`success` 68, `error_during_execution` 1) | 69 | The same |
| `rate_limit_event` | 22 | The same |
| `command_lifecycle` | 41 | The same |
| `system` `init` 70, `status` 68, `thinking_tokens` 271, `task_started` 27, `task_notification` 27, `task_updated` 18, `task_progress` 13, `background_tasks_changed` 35, `hook_started` 22, `hook_response` 22, `compact_boundary` 2 | | The same; all captured here |
| `system` `api_retry` 10, `commands_changed` 4 | | The same line by type (`sdk.d.ts:3721`, `:3883`); **not captured** (section 8) |
| `permission.request` | 4 | **Not a stdout line.** It is the SDK calling `canUseTool`, caused by an inbound `control_request can_use_tool`. `toolName` ← `tool_name`, `input` ← `input`, `options.suggestions` ← `permission_suggestions`, `options.displayName` ← `display_name`, `options.description` ← `description`, `options.toolUseID` ← `tool_use_id`. The request's `request_id` is not recorded; talia must keep it to address the response |

Wire traffic that never appears in a recording, and that a real `ClaudeQuery` must still handle:

- `control_response` lines (consumed by the request layer);
- `control_request hook_callback` for the Stop hook in every turn, and its response;
- `system/session_state_changed` (dropped by the SDK, because the CLI marks them `sdk_host_only`);
- `system/session_title_changed` (absent from the recorded CLI versions' frames; delivered by the SDK today, so the adapter must ignore it harmlessly);
- `elicitation` and `request_user_dialog` requests, which upstream handles through callbacks that the recordings do not exercise.

### 7.3 `runtime_exit`

`{"type":"runtime_exit","status":"success"}` (42, one per `query.open`) is the end of the session's message stream: stdout EOF and process exit. All 42 are `success`.

### 7.4 Field differences between the recorded CLI versions and 2.1.337

Compared by field name per frame kind (recordings on one side, captures on the other):

- **New in 2.1.337, absent from every recording:** `written_at` on most frames; `run_id` on all `task_*` frames; `capabilities`, `user_message_uuids`, `memory_paths`, `scratchpad_path`, `original_cwd`, `additional_directories` and other fields on `system/init`; `permissionMode` on `system/status`; `idle` on `command_lifecycle`; `begun_message_ids` and `credential_expires_at` on `result`; `owed_rows` and `abandoned_blocks` on stream events; `duration_ms` and `summary_is_report` on `task_notification`; `local_command_run` and `agent_id` on `user`.
- **In recordings, not captured here:** `owned_by_subagent` on `task_started`; `error`, `api_error_status`, `api_error_type`, `is_api_error_message` on `assistant` (error turns); `api_error_type` on `result`.
- **Old recordings lack prompt uuids and `command_lifecycle`** (15 recordings are CLI 2.1.111); the adapter's prompt-echo modes exist for this (note 07, section 9.4).
- The `turn_interrupt` recording ends with `query.interrupt` followed directly by `runtime_exit`, with no `result` frame; on 2.1.337 the interrupt produced a `result error_during_execution` first (section 6.4), which upstream would see only if it kept reading before closing.

The adapter reads frames by field, so unknown fields are harmless; the point for talia is that a frame type must deserialize with unknown fields kept or ignored, never rejected.

### 7.5 What a `ClaudeQuery` over the real CLI has to do

In terms of `docs/design/core.md` section 8.2, the transport under the seam must:

1. Build argv and environment as in section 3 and spawn with three pipes.
2. Write `initialize` first; allow prompts to be written straight after it.
3. Run a request table keyed by `request_id` for its own requests, with a deadline per request chosen by the caller (the CLI gives none).
4. Answer every inbound `control_request`: `can_use_tool` and `elicitation` through the adapter's callbacks, `hook_callback` by `callback_id`, anything unknown with an `error` response.
5. Hand every other stdout line to the adapter unchanged, dropping the `session_state_changed` frames marked `sdk_host_only:true` to match what the SDK delivers.
6. Treat `result` as the end of a turn but keep reading: frames for background tasks and whole new turns arrive while idle.
7. On close: end stdin, wait, then signal, as in section 3.4.

---

## 8. What was not captured, and what is still inferred

| Item | Why not | What is known |
|---|---|---|
| `system/api_retry`, usage-limit and other API error turns | Cannot be forced without breaking the network or exhausting the account | Type at `sdk.d.ts:3721`; 10 recorded frames show the shape; the error fields on `assistant` and `result` are in the recordings |
| `system/commands_changed` | Nothing in the scenarios changes the command list | Type at `sdk.d.ts:3883`; 4 recorded frames |
| `request_user_dialog` (`resume_return`) | The CLI raises it when a long-idle session is resumed; the conditions were not reproduced | Request type at `sdk.d.ts:5335`; upstream's handler `onUserDialog` (~15232). The response shape is known only from upstream's handler |
| `control_cancel_request`, either direction | Neither side sent one in any scenario. Forcing the CLI to cancel a pending `can_use_tool` needs a race (for example an interrupt while the request is open) that was not attempted to save quota | Shape at `sdk.d.ts:4039`; the SDK's handling is described in section 4.1 |
| How long the CLI waits for a `can_use_tool`, `hook_callback` or `elicitation` response | Every callback in the captures answered within milliseconds | Hooks may carry a `timeout` in `initialize`; nothing else is known |
| `mcp_oauth_callback_url`, a successful `mcp_authenticate`, `mcp_reconnect` and `mcp_read_resource` | Need an MCP server with real OAuth and resources | Request shapes captured for three of them (error replies); success shapes from upstream's code only |
| `keep_alive` | The CLI sent none in sessions of up to 40 s | The SDK ignores it |
| `auto` permission mode and its classifier frames | Would need the mode to be available on the account and a prompt that triggers it | Two recordings use it |
| Web search, workflows, scheduled wake-ups, nested subagents | Left out to keep quota use small | Recordings `web_search`, `claude_nested_*`; note 08 |
| Upstream's process-group spawner | The captures use the SDK's default spawner so that the wrapper sees exactly what the SDK passes | Run by the launch oracle with a fake CLI (section 3.5): it leaves argv alone and adds three variables to the environment. Not run with a real CLI |
| Behaviour without `CLAUDE_CODE_SDK_READS_SESSION_STATE=1`, and with request ids in another format | Not tested | talia-claude's own ids, 13 characters of the SDK's alphabet, were accepted in one real run |
| The transcript files (`getSessionMessages`, `forkSession`, `getSubagentMessages`) | Not CLI wire traffic | Note 07, section 2.3. Studied in [note 26](26-claude-transcript-files.md) |
| Windows | Not available | |

Still **inferred**, not confirmed by code or capture: that `flush:true` on a CLI request is only a buffering hint; that any unique string is acceptable as a client request id.

The captures show CLI 2.1.337. Where the recordings (2.1.111 to 2.1.326) differ, section 7.4 says how; behaviour of versions in between was not measured.

---

## 9. The captures

They are in `verifier/claude-cli/captures/`, one directory per scenario, made by the scripts in `verifier/claude-cli/tools/` ([README](../../verifier/claude-cli/README.md)). Each scenario drives the real SDK with upstream's options through a wrapper placed at `pathToClaudeCodeExecutable`, so the files hold exactly what the SDK and the CLI wrote to each other.

| Scenario | Shows |
|---|---|
| `plain` | One text turn; `rename_session`, `get_context_usage`, `mcp_status` |
| `permission` | `can_use_tool` four ways: allow, deny, deny with interrupt, allow for the session; `list_permission_rules` |
| `interrupt` | Interrupt during a tool and during text; a normal turn afterwards |
| `model-and-mode` | `set_model`, `apply_flag_settings`, `set_permission_mode` between turns |
| `resume`, `resume-missing` | Resume in a new process, trimmed resume, fork; a missing session |
| `steer` | A `priority:"next"` prompt during a tool; a plain prompt queued during a turn |
| `background-wake`, `monitor-wake` | Background shell and Monitor; turns the CLI starts by itself |
| `background-control` | `background_tasks`, `stop_task` |
| `subagent` | Foreground and background subagent; `SubagentStart` hook; `task_progress` |
| `ask-user`, `plan` | AskUserQuestion and ExitPlanMode through `can_use_tool` |
| `sdk-mcp` | An SDK-hosted MCP server: manifests in `initialize`, `mcp_message` |
| `mcp-http` | A remote HTTP MCP server named `t3-code` added with `mcp_set_servers`; `elicitation`; `mcp_call` and the other MCP requests |
| `compact` | `/compact` |
| `session-hook` | `hook_started` / `hook_response` for a SessionStart hook, with and without `--include-hook-events` |
| `probe` | Upstream's capability probe: `get_usage`, `get_settings` |

**What the scrubber replaced** (`tools/scrub.py`; structure and field names are untouched):

- paths: the working directory → `/work/<scenario>`, the Claude config directory → `/home/user/.claude`, this repository → `/talia`, the upstream checkout → `/upstream`, the home directory → `/home/user`; the user and host names;
- every UUID, renumbered per scenario in order of first appearance (`00000000-0000-4000-8000-000000000001`, …), so equal ids stay equal; `msg_…`, `req_…` and `toolu_…` ids likewise;
- thinking-block signatures → `<signature>`;
- everything under `account`, and the organisation id;
- rate-limit and usage-limit figures → 0, and the values of the `get_usage` and `get_settings` responses;
- the account's own commands, skills, agents, plugins and output styles → one placeholder element per list; its own MCP servers → `user-server-<n>` without configuration or error text;
- the text inside `<system-reminder>` blocks and the body of the compaction summary;
- pids, the messaging socket path, the credential expiry time;
- `t` → milliseconds since the scenario's first record.

Token counts and costs of the individual turns were left as they were. Streamed deltas were rejoined, rewritten and cut again, so a delta boundary may fall elsewhere than in the raw capture.

---

## 10. Corrections made to notes 07 and 08

- **07, header and section 13:** the SDK source *is* in the checkout once dependencies are installed.
- **07, section 2.3:** every "inferred" and "unknown" wire name is replaced by the confirmed one, with a pointer here.
- **07, section 2.4:** the CLI form of each option is corrected: `title`, `systemPrompt.append`, hooks, `promptSuggestions` and `supportedDialogKinds` go in `initialize`; `allowDangerouslySkipPermissions` is `--allow-dangerously-skip-permissions`; `tools` preset is `--tools=default`; `canUseTool` is `--permission-prompt-tool=stdio`.
- **07, section 9.1:** the recordings span CLI 2.1.111 to 2.1.326, not only 2.1.111.
- **07, sections 9.4, 11 and 12:** the mapping to wire frames is confirmed; the risk and the open question about wire names are closed.
- **08, background facts:** the command line also has `--verbose`.

Nothing in note 08's account of wakes was contradicted. Two of its statements are now also seen on the wire: a turn the CLI starts by itself begins with a bare `system/init` and has no `command_lifecycle`, and a Monitor event starts such a turn without a `task_notification`.

---

## 11. What was read

The line numbers in this list are those of 5c94125b. For the correction at the pin: the diff of `ClaudeAdapterV2.ts` to `ClaudeAdapter.ts`, `ClaudeProvider.ts` and `ClaudeExecutable.ts`; `ClaudeAdapter.ts` 1772–2030, 2040–2180, 2386–3000.

- **SDK** (`@anthropic-ai/claude-agent-sdk` 0.3.321): `package.json`; `sdk.d.ts` for the option type, the message unions (lines 5672 and 10145), every `SDKControl*Request` type and the response types; in `sdk.mjs` the transport class (argv, environment, spawn, close, exit errors), the query class (initialize, request and response handling, inbound request dispatch, each public method's request) and the options mapping. `sdk.mjs` is minified; it was read by searching for strings, not line by line, so something outside those parts may have been missed.
- **Upstream**: CAV2 444–470, 499–600, 853–870, 1160–1190, 1852–2460, 2578–2977, 3081–3175, 15040–15140; `apps/server/src/provider/Drivers/ClaudeHome.ts` 30–110; `apps/server/src/provider/ClaudeProvider.ts` 259–296; `pnpm-workspace.yaml` 158–168; `apps/server/package.json`.
- **Recordings**: all 37 files in `verifier/expected/claudeAgent/`, by script (entry kinds, option keys, field names, CLI versions); `simple` and `turn_interrupt` by eye.
- **Captures**: all 18 scenarios, every non-stream frame by eye.
- **For the later pass**: `sdk.mjs` reformatted and read through for the transport class, the query class and the option mapping; CAV2 468–562, 1546–1760, 1905–2075, 2436–2450, 2606–2627, 2748–2965, 4118–4150, 15040–15130; `ClaudeProvider.ts` 259–296; `apps/server/src/process/launchedChild.ts` 1–140; `ClaudeAgentSdkQueryRunner.test.ts` 1–175; the 42 `claude_transcript.ndjson` files of upstream's testkit, by script.

---

## 12. Corrections made by the later pass

Found while building the client (`crates/talia-claude`) and comparing it with upstream's runner and the SDK:

- **3.1:** the `extraArgs` joining rule needs the value to be longer than one character; an empty `settingSources` list still produces a flag; `tools` as a list comes from a read-only runtime policy, not from launch arguments; `--mcp-config` is two arguments.
- **3.3:** the SDK deletes `DEBUG` (it does not merely leave it alone) unless `DEBUG_CLAUDE_AGENT_SDK` is on; "not set" means missing or empty for two of its variables and "no variable of that name in any case" for the third; three more variables are deleted when no `env` is given. The two resume variables depend on the runner's `resume` flag and on the history together, not on `--resume`. `MCP_CONNECTION_NONBLOCKING` comes from the adapter, not the runner. `CLAUDE_CODE_TASK_LIST_ID` is trimmed. The probe sets one more variable. The launch script's shell adds `PWD` and `OLDPWD`.
- **3.4:** who keeps the stderr tail; the CLI writes after its stdin has closed; when the SDK closes stdin by itself.
- **3.5:** the spawner was run (by the oracle); `T3CODE_CLAUDE_CLI` is added there; the retry.
- **4.1, 4.5:** what the SDK answers when a callback is missing, and which requests it leaves unanswered.
- **4.3:** `systemPrompt:[""]` when no system prompt is given.
- **6.2, 7.2, 7.5:** `session_state_changed` is dropped for its `sdk_host_only` flag.
- **7:** the answer key's totals with `extra/`; forks and a subagent lookup occur in upstream's own transcripts.

Not confirmed in that pass, and still as stated above: `control_cancel_request` from a real CLI, `request_user_dialog`, and the readings marked **SDK** only in section 3.3.
