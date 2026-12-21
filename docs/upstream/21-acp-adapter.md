> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 135/254 (53%) of cited lines unchanged, 23% churn in cited files ([drift table](drift.md)). Not yet corrected.

# ACP adapter: `makeAcpAdapterV2`, line by line

- Source: pingdotgg/t3code at commit 5c94125ba, read 2026-12-07.
- Scope:
  - `packages/provider-acp/src/server/adapter.ts`, lines 1–13352.
  - The three flavors the recordings use: `packages/provider-acp-registry/src/server/adapter.ts`, `packages/provider-fx/src/server/{adapter,acpSupport}.ts` and `packages/provider-kiro/src/server/{adapter,acpSupport}.ts`.
  - The parts of `AcpSessionRuntime.ts`, `runtimeModel.ts` and `packages/effect-acp` that decide which frames go out.
  - The replay agent and the testkits that start it.
- Checking: the reading was checked against the 40 ACP recordings in `verifier/expected/{acpRegistry,fx,kiro}/` and against line coverage from `verifier/coverage/` (note 19).
- Pass: second pass. Note 09 was the first pass and read the adapter only from its outline. Section 24 lists where note 09 was wrong.

## How to use this note

This note covers the generic ACP adapter:

- how it starts an ACP agent and which frames it sends, in what order and with which keys;
- how each inbound `session/update` and each agent request becomes T3 provider events;
- the state it keeps between frames, within a turn and across turns.

It is written for whoever ports the adapter to Rust and has to reproduce `verifier/expected/{acpRegistry,fx,kiro}/` exactly.

Conventions:

- A bare line number such as `10528` means `packages/provider-acp/src/server/adapter.ts:10528`.
- `ASR:` means `packages/provider-acp/src/server/AcpSessionRuntime.ts`, `RM:` means `packages/provider-acp/src/server/runtimeModel.ts` and `EA:` means `packages/effect-acp/src/`.
- "Emit X" means `emitProviderEvent({type: X, driver, ...})` (3486). It offers the event to the adapter's unbounded queue, and `sessionRuntime.events` (12375) drains that queue.
- "Context" means the `ActiveAcpTurn` record for the turn in progress (2045).
- "Flavor" means an `AcpAdapterV2Flavor` (459–856), the object of about 80 hooks through which each driver customises the generic adapter.
- "Never ran" means that no line of that range is marked in `verifier/coverage/` for any recording.

Read sections 3 and 22 before trusting a recording as a picture of the wire. All 40 recordings negotiate the ACP **v1 wire format** (even Kiro's responses labelled protocol version 2), and the replay agent compares key sets, not key order.

---

## 1. Which drivers use this adapter

`makeAcpAdapterV2` is called from exactly four places (grep over `packages/` and `apps/server/src`, tests excluded):

- `packages/provider-acp-registry/src/server/adapter.ts`: the `acpRegistry` driver, which runs any agent installed from the ACP registry.
- `packages/provider-fx/src/server/adapter.ts`: `fx`.
- `packages/provider-kiro/src/server/adapter.ts`: `kiro`.
- `apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts`: `antigravity`. It has no recording; see section 27 for its adapter and auth.

The other drivers in the list the task named do **not** use this adapter:

- `cursor` runs on `@cursor/sdk`.
- `muse` runs on `@muse-code/sdk`.
- `opencode` uses HTTP and SSE.
- `pi` has its own stdio RPC.

The coverage data agrees: no line of `adapter.ts` is marked for a cursor, muse, opencode or pi recording.

The ACP recordings are:

| Driver | Recordings |
|---|---|
| acpRegistry | 13 |
| fx | 11 |
| kiro | 16 |
| Total | 40 |

Every one of them runs this adapter against `apps/server/scripts/acp-replay-agent.ts` (section 22).

## 2. Structural map

| Lines | Contents |
|---|---|
| 1–460 | Imports and constants (table in section 20). App-context formatting (200–220), the busy-prompt retry (190–250), the runtime input and extension context types (274–356), `AcpModelSelectionError` (358), per-turn usage (384–446). |
| 459–1002 | The `AcpAdapterV2Flavor` interface, negotiated flags (862), image prompts (871), instance-scoped native ids (878–890), subagent and transcript types (892–960), adapter options (965). |
| 1003–1390 | Default capabilities (1003–1097), `canSwitchModelInSession` (1099), fork-from-turn (1112), the compaction predicates (1140–1148), `negotiatedCapabilities` (1149), MCP context and launchers (1201–1372), `nativeThreadId` (1374). |
| 1390–2670 | `makeProviderThread` (1390), stop messages (1435), tool output helpers, diffs (1595–1718), paths and web search (1719–1826), status maps (1827–1883), plan-mode ids (1884), permission option selection (1889–1918), text-segment and steer types, `ActiveAcpTurn` (2045), wake predicates (2171–2300), subagent records (2314), the standard tool item builder (2387–2574), runtime requests (2607), the snapshot state (2627), the tool-update throttle (2651). |
| 2671–3870 | `makeAcpAdapterV2`: services, then `openSession` starts at about 2740. Identity, state refs, generations and permits, native-response acknowledgements, background and wake state, `publishProviderThreadState` (3499), runtime termination (3663), `makeRuntimeInput` (3745), `resolveItemOrdinal` (3865). |
| 3870–4660 | Provider retry items, proposed plans, the text streams (4061–4540), subagent assistant text and tools (4541–4755). |
| 4756–5257 | The subagent transcript followers. They are only for flavors with `readSubagentTranscript` and never ran. |
| 5258–5625 | `emitSubagent` and `projectSubagentSessionUpdate`. |
| 5625–5975 | Native child sessions. They are for `followAgentWorkState` flavors (claude-acp), and 7% of their lines ran. |
| 5974–6260 | Background-work predicates and finalize rearming. |
| 6260–6818 | `emitTool` (the core tool projection) and `emitNotice` (6777). |
| 6819–7607 | `emitPlan` (6819), loaded history (6977), continuation offers (7038), background mutations (7113–7360), agent terminals (7363), idle failures (7418–7442), the idle settle, request turns and `holdingAgentRequest` (7443–7532), `recordLoadedHistory` (7533). |
| 7607–8153 | `handleSessionUpdate`. |
| 8153–8472 | `activeContext`, approval and user-input requests. |
| 8472–8886 | `cancelPendingRuntimeRequests` (8472), carryover subagents (8532–8870), `markPromptStarted` (8875). |
| 8886–9077 | The per-notification pipeline, client policy, terminal and MCP handlers, late session setup. |
| 9077–9593 | `wireAcpRuntimeHandlers`, which holds `handleRequestPermission` and `handleElicitation`. |
| 9593–9826 | Spawn, start, restart and the replacement runtime. |
| 9826–9990 | `commitReplacementSession`, the initial start, `activateSession`, `validateModelSelection`. |
| 9990–10283 | `configureSession`. |
| 10283–10528 | The `providerSession` record, startup phase, `providerTurnPayload`, the terminalize helpers, `quarantineStoppedRun`, `reportAgentModeChanges`. |
| 10528–10770 | `finalizeTurn` and `scheduleDeferredFinalize`. |
| 10770–10960 | The post-settle command hold and the prompt inactivity watchdog. |
| 10960–11165 | Attachment blocks, `resolvePromptParts`, restart after teardown, app-context commit. |
| 11165–11500 | `followPrompt`. |
| 11500–11965 | `startTurnUnlocked` and `startTurn`. |
| 11965–12245 | `steerWithPrompt`. |
| 12245–12366 | The session-scope finalizer and `sessionHasPendingBackgroundWork`. |
| 12366–13352 | The `sessionRuntime` object: `ensureThread`, `resumeThread`, `compactThread`, `steerTurn`, `awaitBackgroundTasks`, `interruptTurn`, `respondToRuntimeRequest`, `readThreadSnapshot`, `rollbackThread`, `forkThread`. |

## 3. The protocol layer

### 3.1 Negotiation (`EA:client.ts` 590–725, 1100–1310)

`initialize` is sent once, with both generations' fields: `toNegotiatingInitializeRequest`. Its params, in this key order, are:

```
protocolVersion: 2
info:            clientInfo ?? {name: "t3-code", version: "unknown"}
capabilities:    { auth: {terminal: {}}   only if clientCapabilities.auth.terminal
                   elicitation            only if set
                   _meta                  only if set }
_meta            only if initializeMeta is set
clientCapabilities: clientCapabilities ?? {}
clientInfo       only if set
```

The response decides the generation. If it has an `info` key, the generation is 2 and the response is normalised by `normalizeInitializeResponse`. Otherwise the generation is 1 and the response is used as it is. The version number is not consulted.

How the method calls differ by generation:

| Call | v1 | v2 |
|---|---|---|
| `authenticate` | `authenticate` | `auth/login` |
| `loadSession` | `session/load` | `session/resume` with `{type: "start"}` |
| `setSessionModel` | `session/set_model` | fails `methodNotFound` |
| `setSessionMode` | `session/set_mode` | fails `methodNotFound` |
| `setSessionConfigOption` | as given | adds `type: "id" \| "boolean"` |
| `prompt` | the RPC response | waits for the idle `state_update`; a second active prompt on the same session fails with `ACP session '<id>' already has an active prompt.` |
| `cancel` | notification `session/cancel` | notification `session/cancel` |

**What the recordings negotiate.** None of the 40 initialize responses has an `info` key:

- acpRegistry answers `protocolVersion: 1`.
- fx answers `protocolVersion: 1`.
- kiro answers `protocolVersion: 2` with the v1 shape.

So every recording runs generation 1, and the v2 paths are never recorded. One consequence comes from kiro: `initializeResult.protocolVersion` is 2 there. That value turns on prompt-echo suppression (section 8.3) for kiro, and not for the other two drivers.

### 3.2 Where the schemas come from

Types are generated into `EA:_generated/schema.gen.ts` (v2, 10,035 lines) and `schema-v1.gen.ts` (10,591 lines). `EA:compat.ts` (1–461) defines the union types the runtime uses. Its `_t3_unknown` variants carry content blocks, tool content and session updates that the schema does not know.

`scripts/generate.ts` was not read in this pass; note 09 describes it.

### 3.3 Malformed notifications (`EA:protocol.ts` 680–712)

A `session/update` that fails to decode is dropped. The `onUndecodableNotification` hook runs on the payload before the next line is read.

The adapter's hook is `noteUndecodableNotification` (3732). It records an "unread" tool call through `RM:unreadToolCallUpdate`. Later permission requests use that record to mark the changed paths as unknown (`withUnknownChangedPaths`).

Nothing is emitted. Section 21 shows what the `malformed_session_update` recording does with this.

## 4. Process launch and `initialize`

### 4.1 Runtime input (`makeRuntimeInput`, 3745)

Each flavor's `makeRuntime` receives an `AcpAdapterV2RuntimeInput`:

- `cwd`: `runtimePolicy.cwd ?? process.cwd()`.
- `runtimePolicy`.
- `extraRoots`: from `runtimePolicy.workspace.extraRoots`.
- `mcpServers`, `acpMcpServers`, `httpMcpServers` and `processEnvironment`: from `acpMcpContext` (1271; section 13.5).
- `resumeSessionId`.
- `interruptPromptOnCancel`: `flavor.interruptPromptOnCancel ?? false`.
- `clientCapabilities`:

  ```
  { fs: { readTextFile:  flavor.clientFileSystem !== undefined,
          writeTextFile: flavor.clientFileSystem?.writeTextFile !== undefined },
    terminal: clientTerminals !== undefined,
    elicitation: { form: {}, url: {} only with flavor.onUrlElicitation },
    _meta: flavor.clientCapabilitiesMeta, only if set }
  ```

- `clientInfo`: `{name: "t3-code", version: "0.0.0"}`.
- `onTermination`, the outgoing-response hooks that resolve native-response acknowledgements, and `onUndecodableNotification`.

`ASR` then builds the capabilities that go on the wire (`initializeClientCapabilities`, ASR 1904):

```
fs: {readTextFile: false, writeTextFile: false, ...given fs}
terminal: given ?? false
session: {...given session, notices: {}, compaction: {}}
auth          only if given
elicitation   only if given
_meta         only if given
```

So every ACP-adapter `initialize` carries `elicitation: {form: {}}`. The fx, kiro and registry replay flavors set no client file system and no terminals, so `fs` is false and `terminal` is false. Kiro adds `_meta: {kiro: {hooks: {enabled: true, v2: true}}}`. The replay agent matches the whole value as `"<any>"`, so the recordings do not pin these values.

### 4.2 Spawn and start (9593–9660)

- `spawnAcpRuntime(threadId, resumeSessionId?)`, at 9611:
  1. Closes the previous runtime scope and opens a new one.
  2. Reads the MCP context for the thread.
  3. Makes the MCP-over-ACP bridge, if there is an endpoint (`makeRuntimeMcpBridge`, 9593).
  4. Resets `openAgentRequests`.
  5. Calls `flavor.makeRuntime`.
- `startAcpRuntime` (9636):
  1. Sets `loadingSessionId` to the resume id.
  2. Spawns the runtime.
  3. Wires the handlers (section 13).
  4. Calls `runtime.start()`. The whole sequence is wrapped by `flavor.withRuntimeStartup` when the flavor sets it.
- `restartAcpRuntime` spawns and wires, but does not start. Section 19 says where that is used.

### 4.3 `ASR` start (ASR 2342–2620)

`initialize` is memoised and has a 90 s startup timeout (`withStartupTimeout`, which fails with `<method> timed out waiting for RPC response`). The `initialize` params are `{protocolVersion: 2, clientCapabilities, clientInfo, _meta?}`, and the client turns them into the negotiating frame of section 3.1.

**Authentication.** No `authenticate` frame is sent in the normal case. One goes out in two cases:

- `authenticateEagerly` is set, which only agy does. The frame is `{methodId: authMethodId ?? ""}`, sent before session setup.
- Session setup fails with -32000 ("auth required") and `authenticateOnAuthRequired !== false`. Then `authenticateAfterRequired` chooses a method with `selectAcpAgentAuthMethod`: the configured id if it is set, otherwise the first method whose `type` is undefined or `"agent"`. It fails in three cases:
  - the configured id is not advertised: `ACP agent did not advertise configured authentication method "<id>"`;
  - the method's type is neither undefined nor `agent`: `ACP authentication method "<id>" requires <type> authentication, which cannot run inside a headless provider session`;
  - there is no method id at all: the original error.

  Otherwise it sends `authenticate {methodId}` and retries session setup once.

The replay agent advertises `authMethods: [{id: "replay"}]` and the testkit configures `authMethodId: "replay"`. Since `session/new` succeeds, no recording contains `authenticate`.

### 4.4 Session setup frames

`sessionSetupFields` (ASR 2408) returns two optional fields:

- `additionalDirectories`: `options.additionalDirectories` followed by `extraRoots`. The `extraRoots` part is added only when the agent advertises `sessionCapabilities.additionalDirectories`.
- `_meta`: `flavor.sessionMeta(initializeResult)`. fx sets `{fx: {profileMcpServers: true}}`.

| Request | Params, in key order |
|---|---|
| `session/new` | `cwd, mcpServers, additionalDirectories?, _meta?` |
| `session/load` | `sessionId, cwd, additionalDirectories?, _meta?, mcpServers` |
| `session/resume` | `sessionId, cwd, additionalDirectories?, _meta?, mcpServers` |
| `session/fork` | `sessionId, cwd, additionalDirectories?, _meta?, mcpServers, _meta: forkMeta` (when a fork meta is given, it replaces the session `_meta`) |
| `session/close` | `{sessionId}` |
| `session/cancel` (notification) | `{sessionId, _meta?: cancelMeta}` |
| `session/prompt` | `{sessionId, prompt, _meta?}` |
| `session/set_config_option` | `{sessionId, configId, value: String(value)}`, or `{sessionId, configId, type: "boolean", value}` for a boolean |
| `session/set_mode` (v1 only) | `{sessionId, modeId}` |
| `session/set_model` (v1 only) | `{sessionId, modelId, _meta?}` |

**Which MCP servers are sent** (`sessionMcpServers`, ASR 2389):

1. `acpMcpServers`, if the agent advertises `mcpCapabilities.acp` and the list is non-empty.
2. Otherwise `httpMcpServers`, if the agent advertises `mcpCapabilities.http` and the list is non-empty.
3. Otherwise plain `mcpServers`.

HTTP-typed entries are then removed unless the agent advertises `http` or the flavor sets `acceptsUnadvertisedHttpMcp`. In the recordings `mcpServers` is `[]`: the testkits provide no MCP session, and with no session `acpMcpContext` returns empty lists.

**Resume at start.** With a resume id, `session/load` is sent when the agent has `loadSession` and `resumeMethod !== "resume"`. Otherwise `session/resume` is sent if `sessionCapabilities.resume` is advertised. Otherwise setup fails with -32601 `ACP agent does not advertise session/load or session/resume support`.

`session/load` waits for the response or for a replay idle gap of 2 s (timeout 90 s). Its errors are `session/load timed out after replay idle` and `session/load timed out waiting for RPC response or replay idle gap`.

**After setup**, `ASR` keeps:

- the mode state, from `parseSessionModeState`;
- the config options;
- `modelConfigId`.

Notifications that arrive while the runtime is still starting are mostly dropped. Startup metadata updates are buffered instead: the latest of each kind per session, at most 32. They are replayed once the session id is known (ASR 1832–1846, 2580–2595).

### 4.5 The initial start (9873–9918)

1. `unsetOptionDefaults` is read from the flavor before the session exists.
2. `startAcpRuntime(threadId, input.initialNativeThreadId)` runs.
3. If it fails with method `session/load` or `session/resume` while a native id was given, the failure is stored in `initialSessionActivationFailure`. Then `itemIdentityVersion` becomes 2 and a fresh session is started with `session/new`. The stored error is thrown once, the first time `activateSession` is asked for that same id (9926).
4. `activeSessionId`, the session setup and the terminal environment are recorded, and events are drained.
5. Capabilities come from `negotiatedCapabilities` (1149). It overrides several static flags with what the agent advertised:
   - `canReadThreadSnapshot = loadSession === true`;
   - `canForkThread = sessionCapabilities.fork != null`;
   - fork-from-turn only when the flavor supports it;
   - `supportsActiveSteering` is or-ed with `steersWithPrompt`;
   - `supportsMcpTools` is always true;
   - `providerCanReadConversationSnapshot = loadSession`;
   - `supportsModelSwitchInSession` comes from config options or the models list.
6. `canLoadSession`, `canResumeSession` and `supportsImagePrompts` are computed.
7. `configureSession(started, modelSelection, runtimePolicy, unsetOptionDefaults)` runs (section 5). The defaults are passed only when the session is new.
8. The `providerSession` record is built (10284), with keys in this order:

   ```
   id, driver, providerInstanceId, status: "ready", cwd, model,
   capabilities, createdAt, updatedAt, lastError: null
   ```

   `cwd` is `runtimePolicy.cwd ?? process.cwd()`. `startupPhase` is added or removed later by `reportStartupPhase` (10333). It is `"resume"` while a session is loading and `"launch"` while a restart is pending and no turn is open. Each change emits `provider_session.updated`. `refreshModelSwitchCapability` (10310) only ever turns model switching on, and also emits `provider_session.updated`.

## 5. Session configuration (`configureSession`, 9990–10283)

`configureSession` runs at three points:

- when the session opens;
- when a turn or `resumeThread` activates a different session;
- when a turn arrives with a different model selection, interaction mode or runtime mode (11550).

Steps, in order:

1. **Clear `activeSelection`.** An `AcpRequestError` -32602 becomes `AcpModelSelectionError`, whose message is `The agent did not accept the model "<model>". Choose another model for this provider, then retry.` (358).
2. **Model.**
   - If the flavor has `applyModelSelection` (fx, kiro), it is used.
   - Otherwise `applyCatalogModel` runs.
     - If the model config option is a select (`findModelConfigOption`: `id === "model"` or `category === "model"`), the requested model must be among its choices unless it is a custom model. It is then written with `setConfigOption(id, model, {resendCurrentValue: flavor.alwaysSetModel})`.
     - Otherwise, if the session's `models` list offers the model, `session/set_model` is sent, but only when `currentModelId` differs.
     - Otherwise the model stays pending if some explicit option matches a live option that is not a mode, because a provider switch can change the catalog. If not, `validateModelSelection` fails with `The requested model is not available in this session.`
   - The empty model, `"default"` and `"auto"` are never written.
   - `ASR.setConfigOption` sends no frame when the cached value already matches (ASR 2289).
3. **Option selections.** The explicit options come first, then `unsetOptionDefaults` that are not explicit. From that list:
   - options in `flavor.ownedModelOptionIds` are dropped (fx: `mode`; kiro: `reasoningEffort` and `mode`);
   - mode choices above the ceiling are dropped. The ceiling is `maxRuntimeMode` if the flavor has no `runtimeModeForSessionMode` or if `runtimeMode` exceeds `maxRuntimeMode`; otherwise it is `runtimeMode`.

   Two values are rewritten: `ACP_EMPTY_OPTION_VALUE` becomes `""`, and `ACP_LITERAL_EMPTY_OPTION_VALUE` becomes `ACP_EMPTY_OPTION_VALUE`. The synthetic mode option (`ACP_SESSION_MODE_OPTION_ID`) is split off unless the agent itself has an option with that id.
4. **Write each option the session advertises.**
   - Options the session does not advertise are logged (`ACP session does not expose requested configuration option(s)`) and skipped.
   - A select value that the option does not list is skipped.
   - The write is `session/set_config_option`. A -32602 is logged (`ACP session rejected a configuration option value`); any other error fails.
5. Retry the pending model.
6. **Policy options.** Kiro's `autopilot` comes from `sessionConfigForPolicy`: `"on"` only for full access with no approval or sandbox policy. It is written only if it is advertised and differs from the current value.
7. **Policy mode.** fx's `sessionModeForPolicy` gives `ask`, `auto` or `full-access`, and `setMode` is called with it. `ASR.setMode` (ASR 2984) does nothing if the mode is already current. Otherwise it writes the mode-category select option if there is one; else, on v1 with mode state, it sends `session/set_mode`. fx wraps `setMode`: the first mode write after start or load goes out as a raw `session/set_config_option {sessionId, configId: "mode", value}` (`withFxSessionMode`).
8. **Requested mode.** It is applied with `setMode` unless the mode is locked to the policy (fx), it is not advertised, or it is already current.
9. **Plan mode.**
   - In plan interaction mode, the build configuration is saved once per session: the mode id and the mode-category options. Then the first mode whose id ends in `plan` or `architect` (after the last `#`) is selected, and each mode-category option is set to its plan choice.
   - Outside plan mode, the saved build configuration is restored and forgotten.
10. **Finish.** `validateModelSelection` runs again. `configuredModes` and `configuredRuntimeMode` are recorded, and `flavor.onSessionConfigurationUpdate` is called (only the registry has it, and only with a runtime coordinator).

**What the recordings show:**

- fx sends one or two `session/set_config_option` frames before the first prompt: the mode, then `effort` = `"medium"` when the agent offers it (`applyFxEffortDefault`).
- kiro writes `model` and `effortLevel` (`kiro_effort`, `kiro_model_switch`).
- `applyKiroEffort` waits up to 2 s on `configOptionChanges` for the model's advertisement. This is the one place configuration depends on timing.

**Mode changes reported back.** After a turn, `reportAgentModeChanges` (10494) compares the live mode values with the configured ones. A mode the agent changed itself is reported as `thread_model_selection.updated {driver, threadId, instanceId, changes: [{id, from, to}]}` and adopted into `activeSelection`.

## 6. Prompt turns

### 6.1 `startTurn` (11505–11964)

`startTurn` holds `runtimeTransitionPermit` for its whole run. It returns once the prompt fiber has been forked, before the agent answers.

1. Wait for any runtime teardown. A turn that is still open fails with `ACP provider turn <id> is still active` (reason `previous_turn_active`).
2. Adopt the provider thread's item-identity version and install the turn's runtime policy. A load can call client methods, so the policy must already be in place.
3. The requested session id is `providerThread.nativeThreadRef.nativeId`. If it is missing: `Provider thread <id> is missing its ACP session id`.
4. If a restart is pending, restart the runtime (section 19).
5. If the active session differs or the runtime restarted, activate the session (`activateSession`, 9919):
   - It sets startup phase `"resume"`.
   - It sends `session/resume` when the agent can resume and either the flavor prefers resume or the agent cannot load. Otherwise it sends `session/load`.
   - If neither is available: `ACP driver cannot load or resume session <id>`.
   - It is followed by `configureSession`.

   **This never ran in any recording:** none of them restarts or switches sessions.
6. Otherwise, reconfigure if the selection or the modes changed.
7. **Compaction.** A message that is exactly `/compact` with no attachments needs support, or the turn fails with `ProviderCompactionUnsupportedError`:
   - The registry (`compactViaAdvertisedCommand`) waits up to 2 s for the session's `available_commands_update` and requires a `compact` command.
   - Kiro (`compactSession`) requires `_kiro/session/compact` among the agent's extension methods.
8. Validate the model again. Record `lastTurnRoute`, and reset the per-turn wake bookkeeping.
9. Build the prompt with `resolvePromptParts` (section 6.2), unless this is a continuation turn.
10. Derive the turn ids:
    - `nativeTurnId = "<sessionId>:turn:<providerTurnOrdinal>"`;
    - `providerTurnId = derive.providerTurn({driver, nativeTurnId: scoped})`.

    With item identity version 2, the scoped id is `provider-instance:<encodeURIComponent(instanceId)>:<nativeTurnId>` (878–890). That gives, for example, `provider-turn:provider:acpRegistry:native-turn:provider-instance%3AacpRegistry%3Agrok-replay-session-1%3Aturn%3A1`.
11. Build the context. `contextUsage` is the session's remembered usage, else the thread's, else null. `nativeMetadata` is the thread's metadata merged with the remembered metadata. `outgoingPrompt` is set only when `initializeResult.protocolVersion === 2`. Carryover subagents of the same session are rehydrated; the transcript followers of others are stopped.
12. Emit `provider_turn.updated` with `providerTurnPayload(context, "running", null)` (10368). Its keys are:

    ```
    id, providerThreadId, nodeId: rootNodeId, runAttemptId,
    nativeTurnRef, ordinal, status, startedAt, completedAt,
    turnTokenUsage   only when the turn is terminal
    ```

    `nativeTurnRef` is weak, on `nativeTurnId`, until a native prompt id is known. Then it is strong, on that id. Kiro learns it from a `session_info_update` with `_meta.kiro.kind "user_message_id_assigned"` (section 8.1).
13. Emit `provider_thread.updated` with the thread:
    - `providerSessionId`;
    - `status: "active"`;
    - `contextUsage` and `nativeMetadata`;
    - the goal: `{objective, status: "active"}` for a native `/goal`, or `null` when an earlier goal existed;
    - `updatedAt`: the turn start.
14. Remember the user message for snapshots. No event is emitted for it.
15. Resolve `turnAttached`. A continuation turn drains the wake buffer instead of prompting (section 16).
16. Start watching the prompt outcome if the flavor wants it (`watchPromptOutcome`, none of the three replay flavors) and start the inactivity watchdog if the flavor has `promptInactivityTimeout` (none does).
17. Fork `followPrompt`. Its prompt is `sendPromptWhenIdle` (225), which retries `session/prompt` every 1 s while the agent answers `Agent is already processing…`. For Kiro compaction, the prompt is instead `_kiro/session/compact {sessionId}` with a synthetic `{stopReason: "end_turn"}`.

Errors become `ProviderAdapterTurnStartError`. It carries `refusedBeforePrompt: true` when the cause is a model-selection error or unsupported compaction (380).

### 6.2 The prompt blocks (`resolvePromptParts`, 11031)

**Instruction state:** `{interactionMode, hasT3Mcp: MCP session present, hasDeviceTools, toolExposure?}`.

**The text:**

1. `flavor.rewriteUserText` runs first, if set.
2. `providerMessageTextWithAttachmentPaths` adds the saved attachment paths.
3. The text is a native slash command when it starts with `/` after leading whitespace.
4. `t3AcpPromptWithInstructions({prompt, state, previousState?})` wraps it. `previousState` is the state last delivered to the session, and is omitted after a compaction.

**Runtime instructions:** `buildRuntimeInstructions` with these inputs:

- `agentFeedback`: the turn's value when there is a T3 MCP session, else `"off"`;
- `harness`: `runtimeHarness ?? driver` (fx: `"fx"`; kiro: `"Kiro"`; registry: `"acpRegistry"`);
- `model` and `runtimePolicy`;
- `pullRequestLinking`: true unless the session carries it itself.

They are sent only for a non-slash prompt, and only when the session was compacted or the text differs from what the session last accepted.

**Block order:**

1. one text block per app-context entry not yet delivered, formatted `<external_<key> updated_at="…">text</external_<key>>` (200);
2. the prompt text, if it is non-empty;
3. attachment blocks;
4. the runtime instructions.

With no blocks at all, the turn fails with `ACP turn requires non-empty text or attachments`.

**Attachment blocks.** Images are sent as `{type: "image", data: base64, mimeType: sniffed ?? attachment.mimeType}`, but only if image prompts are supported. Otherwise the saved path in the text is all the agent gets. The errors are `Invalid attachment id '<id>'`, `Failed to read attachment '<id>'` (reason `attachment_unreadable`) and `Failed to build ACP attachment prompt`.

**Delivery is recorded only after acceptance.** The instruction state, runtime instructions and app context are recorded in `followPrompt` (11214), after a response whose `stopReason` is not `cancelled`, `refusal` or `error`. A refused or failed prompt therefore sends its notes again next time. A runtime restart clears all of it (11135).

**In the recordings** the first prompt is two text blocks:

```
<t3_code_instructions>…</t3_code_instructions>\n\n<user_request>\n…\n</user_request>
<runtime_info>In case you're asked: you are running in T3 Code through the <harness> harness. …
```

There is no MCP session and no app context.

### 6.3 `ASR.prompt` (ASR 2895)

- Prompts are serialised per runtime.
- Before writing, `prompt` closes the runtime's own assistant segment.
- It sends `session/prompt {sessionId, ...payload}`.
- `dispatched` resolves as soon as the write is admitted; `queued` resolves when the frame is actually written.
- `released` lets a later prompt go out while this one is still open. Steering uses it.
- With `cancelBehavior "wait-for-prompt"` (fx), an interrupted prompt retires the runtime: `The ACP prompt stopped before the agent confirmed completion.`

## 7. Text

### 7.1 Streams (3870–4540)

Each turn has three streams: user, assistant and reasoning. Each stream has one open segment.

- `appendText(kind, text, messageId?)` (4492):
  1. Closes the other streams, in the order user, reasoning, assistant.
  2. Closes the current segment if both it and the new chunk are named and the names differ.
  3. Opens a segment if there is none.
  4. Adopts the message id if the open segment is unnamed.
  5. Appends the text and publishes.
- `replaceText` (4523) does the same for full `user_message`, `agent_message` and `agent_thought` updates, but sets the text instead of appending.
- **Segment native id:** `<nativeTurnId>:<kind>:<n>` when the segment is unnamed, where `n` is the stream's counter. When named, it is `<nativeTurnId>:<kind>:message:<messageId>`. A closed named segment is reopened under the same id.
- **Publishing** (4234): the first emission of a segment is immediate. Later chunks mark it dirty and fork a flush after 50 ms (`ACP_TEXT_FLUSH_INTERVAL`). Closing a segment emits it completed at once. **This is timing-dependent:** under the test clock the 50 ms flush does not fire unless the clock is advanced, so the recordings mostly show the first and the completed snapshot.
- **A tool call closes the open streams** (`closeTextStreamsForNewTool`, 4450). The exceptions are named segments and unnamed assistant text that ends inside a code fence or span (1919).

### 7.2 Emission (`writeTextSegment`, 4080)

For one segment, events go out in this order:

1. **`node.updated`**, for assistant and reasoning only, and only on the first emission or on completion:

   ```
   id, threadId, runId, parentNodeId: rootNodeId, rootNodeId,
   kind: "assistant_message" | "reasoning", status: running | completed,
   countsForRun: false, providerThreadId, providerTurnId, nativeItemRef,
   runtimeRequestId: null, checkpointScopeId: null, startedAt, completedAt
   ```

2. **`message.updated`**, for user and assistant:

   ```
   createdBy: user | agent, creationSource: "provider", id, threadId, runId,
   nodeId (root for user), role, text, attachments: [], streaming: !completed,
   createdAt, updatedAt
   ```

3. **`turn_item.updated`**:
   - type `user_message` with `messageId, inputIntent: "turn_start", text, attachments: []`;
   - type `assistant_message` with `phase: "final_answer"` (only when marked), `messageId, text, streaming`;
   - type `reasoning` with `text, streaming`.

The ids:

- node: `derive.nodeFromProviderItem({driver, nativeItemId: scoped})`;
- message: `messageFromProviderItem`;
- turn item: `turnItemFromProviderItem`.

`nativeItemRef` carries the **unscoped** segment id, weak.

The ordinal is `resolveItemOrdinal` (3865): `providerTurnOrdinal * 100 + itemOrdinals.size + 1`, assigned on first use per native item id. This value is **not** what is stored. In the recordings the stored turn-item ordinals are run-ordinal × 1,000,000 + position (for example `1000002`). They are assigned by orchestration's `TurnItemPositionStore` (`apps/server/.../TurnItemPositionStore.ts` 76). I did not trace how ingestion replaces the adapter's value.

**Marking final answers.** When a turn completes, `markClosingAssistantSegments` (4435) marks every closing assistant segment except the last as `finalAnswer`. A segment is skipped when it is empty, or when it is short (under 180 characters), the last segment is more than twice as long, and it looks like interim narration. The last segment is not marked here.

**Seen in `simple`:**

- reasoning `node.updated` running, then completed `node.updated` and `turn-item.updated`;
- then assistant `node.updated` completed, `message.updated` and `turn-item.updated`.

The native ids are `grok-replay-session-1:turn:1:reasoning:0` and `…:assistant:0`.

## 8. Inbound `session/update`

### 8.1 Pipeline (`projectAcpRuntimeSessionUpdateEffect`, 8886–8970)

Each notification runs under the runtime-callback generation and goes through these steps in order:

1. `flavor.ignoreSessionUpdate`. Kiro drops the `fetch_cloud_config` tool call and its updates until they report completed or failed (`kiro_cloud_config`).
2. A notification with `_meta.isReplay === true` is history, not live output. It is only recorded for snapshots, then the pipeline stops.
3. Prompt-progress bookkeeping. It only does something with an inactivity timeout or a post-settle hold.
4. `flavor.forkFromTurn.nativeTurnId`. Kiro's `user_message_id_assigned` sets `context.nativePromptId`, which makes `nativeTurnRef` strong.
5. `flavor.steering.injectedSteerId`. Kiro's `steering_injected` resolves the waiting steer.
6. `markPromptStarted` (kiro: the first activity after dispatch).
7. Remember embedded terminal ids, and resolve client-terminal content (Devin only).
8. `available_commands_update`: the session's lowercase command names are stored, and the flavor hook runs.
9. `config_option_update` or `current_mode_update`: the session configuration is published.
10. `flavor.normalizeSessionUpdate`. Kiro routes updates that carry `_meta.kiro.agentSubtaskId` to the child session, and strips `[STEERING steer-…]` notes from agent text.
11. A `compaction_update` with status `completed` marks the session compacted.
12. `handleSessionUpdate`.

Errors become `AcpTransportError` `Failed to project an ACP session update`.

Separately, `ASR` handles every notification first (ASR 1819–1900):

- it drops replays, and everything from other sessions;
- it drops `agent_message_chunk` and `agent_thought_chunk` after `drainEvents` closed assistant updates with no prompt open;
- it updates its own mode, config and tool state.

The effect-acp client keeps a list of handlers and buffers notifications until the first handler is registered.

### 8.2 `handleSessionUpdate` (7607–8151)

The checks, in order:

1. Child-session updates of a stopped run are dropped (followAgentWorkState only).
2. Context usage extraction (flavor only).
3. **`terminal_update` and `terminal_output_chunk` are always consumed** (`projectAgentTerminalUpdate`, 7363). If a turn is active and the update is for the root session, they update a tool call:
   - status `inProgress` until the exit status is known, then `completed` for exit code 0 and `failed` otherwise;
   - on the embedded tool calls, or on a synthetic `acp-agent-terminal:<terminalId>` tool call (kind `execute`, title `command ?? "Terminal"`);
   - output is the last 320 KiB.
4. Detached background commands and unawaited tools (background flavors only).
5. The `replyEndsWithUsageUpdate` hook (agy only).
6. **`usage_update` and `session_info_update`** (section 8.4), then return.
7. Native child frames (followAgentWorkState only).
8. The root work state (followAgentWorkState only).
9. Late terminal subagent updates on a finalized turn (`applyFinalizedActiveTurnSubagentTerminal`, 8755; section 15).
10. Post-settle suppression of monitor chatter.
11. A `user_message_chunk` after finalize goes to background mutations only.
12. **No active turn.** Updates go to the wake buffer and carryover subagents (background flavors only); everything else goes to the snapshot history. Nothing is emitted.
13. **Turn finalized: the update is dropped.**
14. **Another session.** Updates for a known subagent session are projected into its child thread (section 15). Assistant text from an unknown session is buffered (at most 256 frames). Anything else is dropped.
15. The post-settle wake hook (flavor only).
16. Output that is not a tool update or a plan closes an open provider-retry item.
17. Steer-boundary hooks (none of the three replay flavors).
18. **Prompt echo** (only when `outgoingPrompt` is set, which is kiro in the recordings). A `user_message` whose content equals the outgoing prompt records its `messageId`. That message and its chunks are then dropped, not projected.
19. The switch:

| `sessionUpdate` | Projection |
|---|---|
| `state_update` | `requires_action` adds a tool `<nativeTurnId>:requires-action` (kind `other`, title `Action required`, status `requiresAction`). Any later state completes it. |
| `agent_message_chunk` | `appendText(assistant, displayText, messageId)` |
| `agent_thought_chunk` | `appendText(reasoning, …)` |
| `user_message`, `agent_message`, `agent_thought` | `replaceText` with the display texts joined by `\n` |
| `tool_call_content_chunk` | Appends text to the tracked tool. Diff chunks contribute `patch.text` or `newText` and their paths. The tool is then re-emitted. |
| `compaction_summary_chunk` | Tool `acp-compaction:<compactionId>`, kind `think`, title `Compact context`, status `inProgress`, with the text appended |
| `user_message_chunk` | **Not projected.** Flavor background mutations and subagent end notices only. |
| any other | `RM:parseSessionUpdateEvent` (section 8.3) |

After the switch, `rearmDeferredFinalize` runs (background flavors only).

### 8.3 `parseSessionUpdateEvent` (RM 1610–1876)

| Update | Parsed event | Adapter action |
|---|---|---|
| `tool_call` | `ToolCallUpdated`, fallback status `pending` | `emitTool` |
| `tool_call_update` | `ToolCallUpdated` | `emitTool` |
| `plan` | `PlanUpdated {nativePlanId: "legacy", kind: "items"}`; a blank step becomes `Step <i+1>` | `emitPlan`, turn-scoped |
| `plan_update` | items, markdown, file or unknown; a blank `planId` is ignored | `emitPlan`, session-scoped |
| `plan_removed` | `{kind: "removed"}` | `emitPlan` |
| `compaction_update` | tool `acp-compaction:<id>` `Compact context`; `completed`, else failed for `failed` or `cancelled`, else `inProgress` | `emitTool` |
| `usage_update` | `{usedTokens: used, maxTokens: size if > 0, cost?: {amount, currency (trimmed, at most 32 characters)}}` | section 8.4 |
| `session_info_update` | `{title?, updatedAt?}`; trimmed, cut to 1,024 and 128 characters; an explicit null is kept | section 8.4 |
| `notice` | `{severity (at most 64, default "info"), title (at most 1,024, must be non-empty), description? (at most 4,096)}` | `emitNotice` |
| `config_option_update`, `current_mode_update`, `available_commands_update` | runtime state only | — |
| `_t3_unknown` | `UnknownUpdate` | tool `<nativeTurnId>:unsupported:<type>`, kind `other`, title `Unsupported ACP update: <type>`, status `completed` |

`agent_message_chunk` display text comes from `acpContentBlockDisplayText`. Content text is cut to 65,536 characters, and `data:` URIs are blanked.

### 8.4 Usage and session info (7650–7690, 3499)

These two updates never touch turn content.

- `usage_update` replaces the session's context usage, and the context's.
- `session_info_update` merges into the session's native metadata.

Both then call `publishProviderThreadState`, which emits `provider_thread.updated` with the known thread:

- status `active` while a turn is open, `idle` otherwise;
- the current `contextUsage` and `nativeMetadata`;
- `updatedAt`: now;
- `sessionScoped: true` only when there is no turn.

This is why kiro's `simple` stores eleven extra `provider-thread.updated` events between the turn start and the first item: kiro sends a `session_info_update` for every state change.

## 9. Tools (`emitTool`, 6260–6776)

1. Merge with the previous state (`RM:mergeToolCallState`, 975):
   - an explicit null clears kind, title or status;
   - otherwise the new value wins, else the old one;
   - `data` and changed paths are merged.

   Then apply `flavor.normalizeToolCall`.
2. **Stop race.** On an interrupted turn, a tool that now reports `failed` and that the flavor recognises as cancelled is remembered as stopped. Its status becomes `interrupted`. Registry and kiro have no `isCancelledToolCall`, so `stoppedToolStatus` makes any tool that fails after Stop `interrupted` (1868). fx uses `fxToolCallWasCancelled`.
3. **Subagent tools.** If `extractSubagentUpdate` recognises the tool (fx `subagent`, kiro `invoke_sub_agent`), the tool becomes a subagent (section 15). No tool row is emitted unless the update sets `suppressNormalTool: false`.
4. **Throttle** (`shouldPersistToolUpdate`, 2651). An update is emitted when it is any of these:
   - the first;
   - terminal;
   - a status change;
   - a title change;
   - a change in visible output;
   - every tenth skipped update (`TOOL_UPDATE_PERSIST_EVERY`).
5. **Ids.**
   - native item id `<sessionId>:tool:<toolCallId>`;
   - node and turn item derived from its scoped form;
   - `nativeItemRef` is `{driver, nativeId: toolCallId (raw), strength: "strong"}`;
   - the ordinal comes from the native item id;
   - `startedAt` is when the tool was first seen; `completedAt` is set only for a terminal status.
6. Emit `node.updated` with kind `tool_call`. A `pending` status is shown as `running`, and `countsForRun` is **true**.
7. Emit `turn_item.updated`. The base keys are:

   ```
   id, threadId, runId, nodeId, providerThreadId, providerTurnId, nativeItemRef,
   parentItemId: null, ordinal, status, title (toolCall.title ?? null),
   startedAt, completedAt, updatedAt
   ```

   The type-specific part depends on the tool:
   - **`acp-compaction:` tools** become a `compaction` item: `driver`, `summary?` and `beforeTokenCount?` (the context's used tokens). On completion the context usage is cleared and the session is marked compacted.
   - **MCP tools** (`extractMcpToolCallIdentity`) become `dynamic_tool` with `toolName: "<server>.<tool>"`, the input, the MCP result output and the presentation fields. Results T3's own MCP server recorded are claimed by key `<toolCallId>\0<tool>\0<hash(input)>`.
   - **Everything else** goes through `buildAcpStandardToolTurnItem` (2387):

| Kind | Item |
|---|---|
| structured `changes` | `file_change {fileName, changes, diffStr?}` |
| `read` | `dynamic_tool`, `toolName "Read"`, title `formatReadToolLabel(path)` or `title ?? "Read file"`, input, output |
| `search` | `web_search` when `acpBackendWebSearch` recognises it, else `file_search` with `pattern` and grep-parsed results |
| `execute` | `command_execution {input: command, output, exitCode}`; `exitCode` only when completed or failed |
| `edit`, `delete`, `move` | `file_change` with a snippet edit or `diffStr` (`acpToolCallDiffPatch`, 1656) |
| `fetch` | `web_search` with `patterns: [path]` and `results: [{url, snippet?}]` |
| other | `command_execution` for monitor or bash results, else `dynamic_tool {toolName: title ?? kind ?? null, input: rawInput ?? {}, output?}` |

**Tool statuses** (`toolStatus`, 1844): `completed`, `failed` and `pending` keep their names; `requiresAction` becomes `waiting`; anything else is `running`.

**Diffs.** A v1 diff (`{path, oldText?, newText}`) is formatted with jsdiff: three lines of context, at most 1,000 edits, file headers only. A missing `oldText` uses `/dev/null` as the old name. A git patch that starts at `@@` gets a synthetic header, with paths quoted by `JSON.stringify`.

## 10. Plans and todo lists (`emitPlan`, 6819)

- Open text streams are closed first.
- **Scope.** Plans from `plan` are turn-scoped; those from `plan_update` and `plan_removed` are session-scoped.
- **A new plan** gets:
  - native item id `<nativeTurnId>:plan:<encodeURIComponent(planId)>`;
  - a plan id from `allocate.plan({threadId, runId, driver})`;
  - an origin (run, root node, provider thread, turn, ordinal) that later updates keep.
- **Items** become steps:
  - each step is `{id: "acp-step-<i+1>", text, status}`;
  - `i` is the index in the original list, **including cancelled entries, which are then dropped**;
  - `inProgress` becomes `running`, `completed` stays, and anything else is `pending`.

  The plan's kind is `todo_list`. Its status is `completed` when every step is completed, otherwise `active`.
- **Markdown, file and unknown content** become `proposed_plan` with this markdown:
  - the markdown itself;
  - `Plan file: <uri>`;
  - `[Unsupported ACP plan content: <type>]`.
- **Removal** sets the latest plan to `superseded`.
- **Emits, in order:**
  1. `node.updated`, kind `todo_list` or `plan`, `countsForRun: false`;
  2. `plan.updated {plan}`;
  3. `turn_item.updated`, type `todo_list` with `{planId, steps, explanation?}`, or `proposed_plan` with `{planId, markdown, streaming}`.

`todo_list` is the recording for this path.

## 11. Notices (`emitNotice`, 6777)

- The native id is `<nativeTurnId>:notice:<itemOrdinals.size>`, taken before the ordinal is assigned.
- Emits one `turn_item.updated`:
  - type `system_notice`, status `completed`;
  - level `warning` or `error`, otherwise `info`;
  - message `title`, or `title\n\ndescription` when there is a description;
  - `startedAt`, `completedAt` and `updatedAt` are all now.
- **Key order:** `type` comes before `status` here, unlike in the other items.

No recording has a notice.

## 12. Ending a turn

### 12.1 `followPrompt` (11173–11500)

Each prompt gets a sequence number. A steer prompt supersedes the earlier one, and a superseded prompt settles nothing.

**On a response:**

1. Add the usage, for flavors that report per-turn usage (glm).
2. Resolve `promptWireSettled`.
3. Record the delivered notes (section 6.2).
4. Return if the turn is finalized, the flavor follows agent work state, or the prompt was superseded.
5. Run the outcome check, if the flavor has one, unless the turn was interrupted or the stop reason is `error` or `cancelled` (`11295–11345`). Antigravity snapshots the last SQLite step index before each prompt and reads the new last step from the same managed session log. A typed `refusal` is a quota failure even without a step. An error step can supply a quota reset, break the thread on an invalid saved thinking signature, give a Google account verification action, or expose another provider error. A 404 after a planner response warrants one automatic `continue` if prompt steering is available; that planner evidence can precede the steer. Other hidden failures require a runtime restart. See `AntigravityTurnOutcome.ts` and `AntigravityAdapterV2.ts:369–371`.
6. Compute the failure: the hidden failure from the outcome check, else `stopReasonFailure(stopReason, error)` (7432):
   - `error` → `idleErrorFailure`;
   - `refusal` → `The agent refused this request. The agent's next turn won't include this message or its reply.`
   - `max_tokens` → `The agent stopped because its reply reached the output token limit.`
   - `max_turn_requests` → `The agent stopped because it reached its request limit for this turn.`

   All three are `{class: "provider_error", code: stopReason}`.
7. Compute the status:
   - `failed` if there is a failure;
   - for `cancelled`: `interrupted` if the user stopped the turn, else `cancelled`;
   - otherwise `completed`.
8. **On failure**, mark open foreground tools `failed`, then `finalizeTurn(failed, failure, {childTurnsContinue: background work survives})`.
9. **With deferred background work or a pending reply** (agy and hermes only), hold the turn open (section 16).
10. **On a `cancelled` the user did not ask for**, wait 3 s (`ACP_UNREQUESTED_CANCEL_EXIT_GRACE`) and then finalize as `cancelled`. If the agent exits in that window, its exit fails the turn instead.
11. **Otherwise** `finalizeTurn(status)`.

**On an RPC error:**

1. The turn counts as interrupted if it was interrupted, or if a native close was pending and the error is -32800.
2. If the flavor asks for it, a restart is required.
3. If the agent answered with an `AcpRequestError`, only **unstarted** (`pending`) foreground tools are failed, because the agent may still finish what it started. Any other error means the process or pipe is gone: all open tools fail, subagents fail and background work is cleared.
4. `finalizeTurn(interrupted | failed, flavor.promptFailure(error) ?? makeProviderFailure({cause, class: "provider_error"}))`, then log `orchestration-v2.acp-prompt-failed`.

`acpRegistryPromptFailure` maps an `AcpRequestError` to `{message: errorMessage, code: String(code), class: "provider_error"}`. Mistral Vibe's -31001 maps to `usage_limit`. kiro's `kiroPromptFailure` is the same without the Mistral case.

### 12.2 `finalizeTurn` (10528–10766)

`finalizeTurn` runs only once per turn. The settled status is `interrupted` whenever the turn was interrupted. In order:

1. Stop the inactivity watchdog.
2. If the flavor makes subagents idle on completion, emit them `idle`, or with the settled status.
3. **Close open work:**
   - completed: mark open foreground tools `completed`;
   - interrupted or cancelled: mark open tools `interrupted`, and subagents too after a stop that quarantined the run.
4. Clear MCP tool results. Settle pending prompt steers, close the text streams, mark final answers (on completion), and flush subagent text.
5. Close any provider-retry item, unless the turn failed.
6. **Compaction.**
   - A completed `/compact` command marks the session compacted.
   - A completed compaction message that produced no `acp-compaction:` tool clears the context usage. It also emits a `turn_item.updated` (no node), with native id `<nativeTurnId>:compaction`, type `compaction`, status `completed` and title `Context compacted`.
7. `reportAgentModeChanges`.
8. **Emit `provider_turn.updated`** with the settled payload. `turnTokenUsage` comes from `acpPerTurnPromptUsage` (410). With no usage it is `{usageScope: "main_agent", usageStatus: "unavailable", hasSubagents}`. When `flavor.executedModel` is set, it adds `model`.
9. **Emit `provider_thread.updated`.** The thread gets:
   - `providerSessionId`;
   - status `error` when broken, else `active`;
   - `lastRunOrdinal`;
   - `firstRunOrdinal`, kept if already set;
   - `contextUsage` and `nativeMetadata`;
   - `goal: null` when a goal ended;
   - `updatedAt`.
10. **Emit `turn.terminal`.**
    - Failed: `{driver, providerThreadId, providerTurnId, runOrdinal, failureItemOrdinal, status, childTurnsContinue?, failure, retry?, retryStartedAt?, threadDisposition}`. `failureItemOrdinal` is `resolveItemOrdinal("terminal-failure:<providerTurnId>")`.
    - Otherwise: `{…, status, failure: null, threadDisposition}`.
11. Keep subagents with pending background work as carryover for the session.
12. Clear `activeTurn`, report the runtime gone if a restart is pending, and detach background commands (completed only).
13. Offer a continuation run (post-settle flavors only).
14. Resolve `completed`.

**Key order seen in the recordings.** The stored `turnTokenUsage` key order is `usageScope, hasSubagents, usageStatus`, but the adapter builds `usageScope, usageStatus, hasSubagents`. The stored order must come from schema encoding during ingestion. I did not trace it.

## 13. Agent requests

### 13.1 Handler wiring (`wireAcpRuntimeHandlers`, 9077)

`wireAcpRuntimeHandlers` forks a consumer of `runtime.getEvents()`:

- it acknowledges `EventStreamBarrier`;
- `ConfigOptionsUpdated` calls `refreshModelSwitchCapability`;
- `SessionSetupAdopted` calls `adoptLateSessionSetup` (9049), deferred until the session is configured;
- every event goes to `flavor.onSessionEvent`.

It registers these handlers:

- the file-system handlers, only with `flavor.clientFileSystem`;
- the terminal handlers, only with `clientTerminals` (Devin);
- the MCP-over-ACP handlers, only with a bridge;
- the session-update, permission and elicitation handlers.

Client-side requests are judged by the client policy. A refusal is `AcpRequestError.internalError`:

- `The active T3 runtime policy requires approval for <op>. Request permission with session/request_permission before retrying.`
- `The active T3 runtime policy does not allow <op>.`

### 13.2 `session/request_permission` (`handleRequestPermission`, 9140–9340)

1. A post-settle wake request on a non-root session gets `{outcome: {outcome: "cancelled"}}`.
2. The tracked tool call is merged in (`withTrackedPermissionToolCall`).
3. `flavor.extractPermissionQuestion` can turn the request into a user-input question. Its native item id is `<sessionId>:question:<toolCallId>`.
4. **Disposition.** It comes from `(flavor.permissionDisposition ?? acpPermissionDisposition)(policy, request)`. The request's `kind` is filled from the tracked tool, and changed or unknown paths are attached.
   - **allow**: answer `{outcome: {outcome: "selected", optionId}}` at once, with `allow_once`, else `allow_always`, else `cancelled`. **No event is emitted.**
   - **deny**: answer with `reject_once`, else `cancelled`.
   - **ask**: `beginApprovalRequest` (8164):
     1. close the text streams;
     2. allocate `requestId = allocate.runtimeRequest({driver, providerTurnId, nativeRequestId: toolCallId})`;
     3. take the ordinal from `<nativeTurnId>:approval:<toolCallId>`;
     4. emit `node.updated` (kind `approval_request`, `waiting`), `runtime_request.updated` (kind `providerRequestKind(kind)`: `command`, `file-read` or `file-change`; `responseCapability {type: "live", providerSessionId}`) and `turn_item.updated` (type `approval_request` with `requestId, requestKind, prompt?, options?`).
5. **The answer.** `acceptForSession` is downgraded to `accept` when the flavor's approval options do not offer it (kiro). An accept records a session or turn grant in the client policy. The response is `cancelled` for a cancel, otherwise the option chosen by `selectPermissionOptionId` (1889):
   - `acceptForSession` → `allow_always`, else `allow_once`;
   - `accept` → `allow_once`;
   - `decline` → `reject_once`.
6. Errors become `Failed to handle an ACP permission request`.

### 13.3 `elicitation/create` (`handleElicitation`, 9345–9480)

1. **MCP tool approval.** A form with `_meta.codex_approval_kind === "mcp_tool_call"`, or a request id starting with `mcp_tool_call_approval_`, goes through the MCP tool approval policy first. When it allows, the answer is `{action: "accept", content: {}}`.
2. **URL mode** calls `flavor.onUrlElicitation` and answers `{action: "accept"}` or `{action: "decline"}`.
3. **Decline.** A request that is not a form, or has no `requestedSchema`, gets `{action: "decline"}`.
4. **The form** comes from `flavor.extractElicitationForm` (omp, droid, opencode) or `parseElicitationForm(requestedSchema, message, {allowOther: _meta["cognition.ai/allowOther"] === true})`. With no form the answer is decline.
5. **Ask the user** (`beginUserInputRequest`, 8289):
   - native request and item id `<nativeTurnId>:elicitation:<n>`, where `n` is a **session-wide counter starting at 0** (`nextElicitationOrdinal`);
   - emit `node.updated` (kind `user_input_request`), `runtime_request.updated` (kind `user_input`) and `turn_item.updated` (type `user_input_request {requestId, questions}`).
6. **The answer.** No answers gives `{action: "cancel"}`. Otherwise `form.respond(answers)`, which gives `{action: "accept", content}`.

With no active turn the request fails with `ACP agent requested input without an active turn`.

`acp_elicitation` and `acp_titled_multiselect` cover this path. In the multiselect recording the outbound result is `{action: "accept", content: {fixture_areas: ["ui", "schemas"]}}`, and the stored item id ends `…%3Aturn%3A1%3Aelicitation%3A0`.

### 13.4 Answering and cancelling (`respondToRuntimeRequest`, 13075; `cancelPendingRuntimeRequests`, 8472)

**`respondToRuntimeRequest`:**

1. Takes the transition permit and finds the pending request for the current generation. If there is none: `No pending ACP runtime request <id>`.
2. An approval needs a decision: `ACP approval request <id> requires a decision`.
3. A request can be resolved only once: `ACP runtime request <id> was already resolved`.
4. Waits until the native response is admitted to the transport, for at most 2 s.

The response events (resolved request, node and item) are not emitted by the adapter on an answer. Orchestration writes them, and I did not trace that.

**`cancelPendingRuntimeRequests`** settles each pending request: approvals with `cancel`, user input with null. For each one it then emits:

1. `runtime_request.updated` with status `cancelled` and `resolvedAt`;
2. `node.updated` with status `cancelled`;
3. `turn_item.updated` with status `cancelled`.

### 13.5 MCP context (1271)

With an MCP session for the thread, `acpMcpContext` builds four things.

**`servers`** starts with the T3 stdio bridge:

```
{ name: "t3-code",
  command: <self>,
  args: [..., "acp-mcp-bridge"],
  env: [ ELECTRON_RUN_AS_NODE=1,
         T3_ACP_MCP_ENDPOINT,
         T3_ACP_MCP_AUTHORIZATION,
         T3_ACP_MCP_TOOL_EXPOSURE=deferred-proxy   only for "proxy" ] }
```

It is followed by the user's servers. Those routed through the gateway (`<endpoint>/up/<name>`) are bridged the same way.

**`acpServers`** is `[{type: "acp", name: "t3-code", serverId: "t3-code"}, ...]`, followed by the same user entries as `servers`. In both lists, routed servers go last and use the thread bearer, without the exposure header.

**`httpServers`** exists only with `mcpOverHttp`: `[{type: "http", name: "t3-code", url, headers}, ...user servers]`.

**`processEnvironment`** adds `T3CODE_THREAD_ID` and the `T3_ACP_MCP_*` variables.

After initialization, `AcpSessionRuntime.ts:2391–2408` picks ACP, then opted-in HTTP, then stdio. The ACP handlers (`adapter.ts:9021–9043`) are installed before session setup; agents may connect and list tools before answering `session/new`. `mcpOverAcpBridge.ts:117–298` sends `mcp/message` calls and notifications as authenticated HTTP POSTs, tracks `mcp-session-id` and `mcp-protocol-version`, and closes stateful sessions with a bounded DELETE. `apps/server/src/mcp/AcpMcpStdioBridge.ts:228–368` forwards newline-delimited JSON-RPC, including SSE payloads, and orders the two handshake messages without serializing subsequent calls.

The runtime drops HTTP entries without advertised HTTP support, except Antigravity (`AntigravityAcpSupport.ts:130`): it accepts user HTTP servers even without advertising the transport. `resolveAgentTools.ts:23–36` applies project and then thread switches to materialized settings before selecting enabled servers. `mcpEnvironmentReferences.ts:4–83` expands environment references and withholds a server that needs an unset variable with no fallback.

The sibling terminal helper (`AcpMcpStdioBridge.ts:95–212, 366–454`) takes a tool and a JSON object or `-` for stdin. It initializes as `t3-code-acp-cli`, sends `notifications/initialized` and a single `tools/call`, then deletes the MCP session if it has an id. It does not send an exposure header. It prints the result as one line, removing only text parts that exactly duplicate `JSON.stringify(structuredContent)`.

No recording has an MCP session.

## 14. Steering

The three flavors steer in three different ways.

**Registry: no native steering.** The default capabilities have `supportsActiveSteering: false` and `steeringByInterruptRestart: true`. The orchestrator therefore stops the turn and starts a new one. `acpRegistry/message_steering` shows the frames: `session/prompt` 1, a partial answer, `session/cancel`, the prompt answered `cancelled`, then `session/prompt` 2 with the steering text.

**fx: steering by prompt** (`steerWithPrompt`, 11970). It is enabled when the agent advertises `agentCapabilities._meta.fx.steering === true`.

1. The steer is a new `session/prompt` that carries the unsent app context, the text with attachment paths (no instructions) and any images.
2. While the earlier prompt is still open, the frame has `_meta: {fx: {steer: true}}`. Once that prompt has settled, the steer is sent as a plain prompt.
3. If the agent answers -32600 to a prompt that carried the meta, it is resent without it.
4. The earlier prompt is released. Both prompts' responses arrive later; the superseded one settles nothing.
5. The call waits for the steer to be dispatched, or for the turn to complete. If the turn completes first: `Provider turn <id> ended before it could be steered.` An inactive turn: `Provider turn <id> is not active and cannot be steered.`

`fx/message_steering` shows two `session/prompt` frames back to back, the second with `_meta.fx.steer`.

**Kiro: an extension request** (`steerTurn` with `flavor.steering`, 12560).

1. Attachments are refused (`activeSteeringAcceptsAttachments: false` gives `ProviderAdapterSteerRunUnsupportedError`).
2. Kiro drops a steer sent before the prompt starts, so the call first waits up to 2 s for the prompt to start (`cancelAfterPromptStarts.bound`).
3. It sends `_session/steer {sessionId, message}`. The text is the unsent app context joined by `\n`, then `\n\n`, then the text. The answer must be `{queued: true, messageId}`; otherwise -32603 `Kiro did not queue the steering message.`
4. It then races, for at most 2 s (`STEER_DELIVERY_BOUND`), the `steering_injected` session-info update against the prompt settling. If the prompt settles first: `Provider turn <id> ended before it read the steering message.` A steer still unread at the bound is accepted, but its app context is not recorded as delivered.

`kiro_message_steering` shows `_session/steer`, the response `{queued: true, messageId: "steer-…"}`, and `[STEERING steer-…]` notes stripped from the agent text.

## 15. Subagents (`emitSubagent`, 5258)

Only fx and kiro have subagents in the recordings: `fx_subagent`, `fx_subagent_stop`, `subagent`, `kiro_subagent_interrupt`.

1. A failed update on an interrupted turn becomes `interrupted` unless the flavor checks cancellation itself.
2. A non-terminal update after a terminal one is ignored, and so is a repeated terminal.
3. **Ids:**
   - `nodeId = providerNodeId(nativeTaskId)`;
   - `childThreadId = derive.subagentThread({driver, providerInstanceId, nativeThreadId: "<sessionId>:task:<nativeTaskId>"})`;
   - the child root node is `providerNodeId("<nativeTaskId>:child-root")`;
   - the turn item is `providerTurnItemId(nativeTaskId)`, with its ordinal resolved from `nativeTaskId`.
4. **A new subagent:**
   1. emits `app_thread.created` (`makeSubagentChildThread`, with a title from `subagentThreadTitle`);
   2. writes the prompt as a user message in the child thread: native id `<nativeTaskId>:prompt`, ordinal 100, emitting `message.updated` and `turn_item.updated`;
   3. if the child has an ACP session id (kiro), creates a provider thread for it (`forkedFrom` the parent) and emits `provider_thread.updated` with status `idle`;
   4. replays the child's buffered notifications.
5. **On every update**, in this order:
   1. `node.updated`, the subagent node, kind `subagent`;
   2. `subagent.updated {subagent: task}`;
   3. `node.updated`, the child root, kind `root_turn`;
   4. `turn_item.updated`, type `subagent`, with `subagentId, origin: "provider_native", driver, providerInstanceId, childThreadId, prompt, result`.

   The carryover path (8555) emits the same four events in a different order: node, child-root node, `subagent.updated`, item.
6. **Task fields:**
   - `result` is the update's result, else the task's, else the child's assistant text, else null;
   - `model` is trimmed;
   - `completedAt` is set only for terminal statuses.
7. **Child output** (`projectSubagentSessionUpdate`, 5592):
   - assistant chunks are appended to `<nativeTaskId>:message:<messageId | "result">` in the child thread, with a 400 ms flush;
   - tools become `dynamic_tool` items keyed `<nativeTaskId>:tool:<toolCallId>`, with child ordinals counting from 101.
8. **After the parent turn is finalized**, a terminal update for a known subagent is still projected onto the finished turn when the turn completed. Otherwise the subagent state is changed and nothing is emitted (8755).

## 16. Background work and continuation

Background work is gated by flags that are all off for the three replay flavors:

- `enablePostSettleContinuation` and `deferFinalizeForBackgroundWork`: agy and hermes;
- `followAgentWorkState`: claude-acp, and only on ACP v2;
- `toolOutlivesPrompt`, `postSettleCommandHold`, `subagentsOutlivingPrompt` and `readSubagentTranscript`.

The machinery is:

- the wake buffer and continuation offers (7038, 7235);
- the deferred finalize: 3 s debounce, or 2 min while a reply is open (10741);
- the post-settle command hold (10790);
- detached commands and carryover subagents.

Section 25 shows which of it never ran. The continuation turn in `startTurn` (11810–11885) ran 3 of its 70 lines.

`sessionHasPendingBackgroundWork` (12310) is exposed only to flavors that can report background work.

## 17. Interrupt (`interruptTurn`, 12719–13070)

`interruptTurn` takes the transition permit and runs the transition in its own uninterruptible fiber.

**The paths:**

1. **followAgentWorkState with a restart request.** Sends `session/close`, waits at most 10 s and quarantines the run. On a refusal: `The agent refused to close its session; background work may still run`. On a timeout: `ProviderAdapterInterruptTimeoutError {timeoutMs: 10000}`.
2. **Soft interrupt of a settled prompt.** With `preserveRuntimeOnSettledInterrupt`, a prompt that has already settled is not cancelled.
3. **Restart and hard restart.** `restartRuntime` is true when the caller requests a restart or the flavor restarts on every interrupt, unless the interrupt is soft and settled. `hardRestart` additionally needs `terminateRuntimeProcessGroupOnInterrupt`; it kills the process group, and on failure the session is poisoned.
4. **Turn mismatch.** The requested turn is not the active one, for example because it already failed. The adapter logs one of three warnings and returns:
   - with a hard restart and no turn, it also contains the orphan runtime;
   - with settled background work, it also clears it and closes the runtime.
5. **The normal path:**
   1. `context.interrupted = true`; quarantine the run after a hard restart or a requested restart.
   2. Cancel pending runtime requests.
   3. Finalize at once if the turn is already settled or the restart is hard.
   4. Otherwise, if the prompt still runs, call `runtime.cancel`. Kiro first waits for the prompt to start, for at most 2 s (`promptStillRunsAfterHold`, 10476).
   5. Wait for `completed`, for at most 10 s. On a timeout the turn **stays open** and `ProviderAdapterInterruptTimeoutError` is returned, so the user can force-stop.

**`runtime.cancel`** (ASR 2643) sends the notification `session/cancel {sessionId, _meta?}`. How it behaves depends on `cancelBehavior`:

- **Default:** the active prompt fiber is interrupted locally first. That prompt resolves as `{stopReason: "cancelled"}` even if the agent never answers, then the cancel is written.
- **`interruptPromptOnCancel: false`:** the adapter's default, passed to `ASR` through the runtime input (the replay testkit spreads the input into the `ASR` options, `AcpAdapterV2.testkit.ts` 222). The cancel waits, for at most 15 s, until the prompt frame has been written, and the prompt is not interrupted, so the turn ends on the agent's own `cancelled` response. This is the registry and kiro behaviour in the recordings.
- **`"wait-for-prompt"`** (fx): sends the cancel, then waits for the prompt response and drains events, for at most 15 s. On a timeout: `The ACP agent did not finish cancellation. Its process was stopped.`

In every case the turn settles through `followPrompt` with `stopReason "cancelled"` and `context.interrupted`, so its status is `interrupted`.

**What the recordings show:**

- `turn_interrupt` (all three drivers): `session/prompt`, `session/cancel {sessionId}`, then `prompt.cancelled`.
- `stop_background_work_after_failed_turn` and `stop_background_work_after_release`: the turn fails on -32603. The stored failure is `{class: "provider_error", message: "Internal error", code: "-32603", retryable: null}`; the error's `data.message` is not used. The `in_progress` tool is left `running` (agent answered, so only unstarted tools fail). Stop then hits the turn-mismatch path, which only logs (12856–12899 never ran). The stored `command_execution … interrupted` row that follows Stop is therefore not the adapter's doing. I did not trace where orchestration writes it.

## 18. Rollback, fork, snapshot, resume

- **`ensureThread`** (12403):
  - With `forceNewNativeThread`, it refuses while a turn or background work is active (`Cannot replace ACP session while a turn or background work is active`). Otherwise it starts a replacement runtime, which is a new process with a new `session/new`, and commits it (9826): every per-session cache is reset.
  - It returns `makeProviderThread(...)` (1390) with keys in this order:

    ```
    id, driver, providerInstanceId, providerSessionId, appThreadId,
    ownerNodeId: null, nativeThreadRef: strong,
    nativeConversationHeadRef: null, status: "idle",
    firstRunOrdinal: null, lastRunOrdinal: null, handoffIds: [],
    forkedFrom ?? null, contextUsage: null,
    nativeMetadata: {itemIdentityVersion: 2} or null,
    createdAt, updatedAt
    ```

  - It emits nothing. In the recordings the stored provider thread id is orchestration's `pending:run:…` id, not one derived from the session id.
- **`resumeThread`** (12456):
  - A thread in `error` status is refused: `The native session history is unusable.`
  - It activates and configures the session if it differs, and returns the thread as `idle`.
  - The activation branch never ran.
- **`rollbackThread`** (13187):
  - No turn may be active.
  - It uses a replacement runtime and a fresh session, retried once.
  - It returns the thread with the new strong `nativeThreadRef`, `nativeConversationHeadRef: null`, `itemIdentityVersion: 2` and `messages: []`.
  - **The native history is not replayed by the adapter.** It never ran.
- **`forkThread`** (13246):
  - It needs the negotiated fork capability: `ACP driver did not negotiate session/fork`.
  - The fork meta comes from `forkFromTurnMetaFor` (1112). With no turn, or the latest turn, it forks the head. An older turn needs a strong native turn ref and fork-from-turn support, otherwise `ACP session/fork can only fork the current session head`.
  - It sends `session/fork` with kiro's `_meta: {kiro: {messageId}}` and creates the provider thread with `forkedFrom`.
  - `kiro_fork_from_turn` covers it.
- **`readThreadSnapshot`** (13125): sends `session/load` and returns the replayed messages. Its provider payload is `{protocol: "acp.ndjson-jsonrpc", sessionId}`. It never ran.

## 19. Runtime termination and restart

**When the agent process ends** (`handleRuntimeTerminationAtGeneration`, 3663), for the current generation only:

1. A restart is marked as required.
2. Background work is cleared.
3. A held turn fails with `makeProviderFailure({class: "transport_error"})`. A held turn is either a prompt that settled as an unrequested cancel, or one held for outliving tools.

The next `startTurn`, `resumeThread`, snapshot or fork calls `restartRuntimeAfterTeardownIfRequired` (11135). That sets startup phase `"launch"`, spawns and wires a new runtime **without starting it**, and clears the session id, setup and caches. `activateSession` then loads the old session, and the runtime starts lazily inside `loadSession`.

**Prompt inactivity watchdog** (10840–10957). It is for flavors with `promptInactivityTimeout`; none of the three sets one.

- It wakes at least every 60 s, and treats a slice that overran by more than 10 s as host sleep.
- When it fires, it fails the turn with `<harness> sent nothing for <n> minute(s), so T3 Code stopped the turn and restarted the agent. Send a message to continue.`, where `n = max(1, round(ms / 60000))`.
- It never ran.

**Session-scope finalizer** (12249):

1. An open turn is finalized `interrupted`.
2. Pending requests are cancelled. Their acknowledgements fail with `The ACP session closed before its admitted response reached the transport`.
3. **If the agent advertises `sessionCapabilities.close` and nothing is outstanding, `session/close` is sent** (10 s timeout). This is why every fx and kiro recording ends with `session/close` and the registry ones do not: the replay registry agent does not advertise `close`.
4. `flavor.assertComplete` checks that the replay agent consumed every frame.

## 20. Timers and literal values

| Value | Line | Use |
|---|---|---|
| `"acp.ndjson-jsonrpc"` | 174 | snapshot provider payload |
| 3,000 ms | 177 | deferred-finalize debounce |
| 2 min | 179 | quiet limit while a reply is open |
| 3 s | 181 | grace after a cancel nobody asked for |
| 1 s | 182 | busy-prompt retry |
| 2 s | 184 | wait for advertised commands before `/compact` |
| 60,000 ms / 10,000 ms | 185–186 | inactivity slice and host-sleep tolerance |
| 50 ms / 400 ms | 251, 254 | text flush, subagent text flush |
| 2 s | 1106 | `STEER_DELIVERY_BOUND` |
| 5 s | 2161 | prompt-outcome check timeout |
| 10,000 ms | 2647 | Stop confirmation |
| 10 | 2648 | `TOOL_UPDATE_PERSIST_EVERY` |
| 2 s | 3220 | native-response admission timeout (`Timed out waiting for an admitted ACP response to reach the transport queue`) |
| `providerTurnOrdinal*100 + n + 1` | 3869 | adapter item ordinal (section 7.2) |
| 90 s, 2 s, 15 s | ASR 88–92 | session load timeout, load replay idle gap, cancel timeout |
| 2 s | kiro | effort waits for the model advertisement; cancel and steer wait for prompt start |

Ids that reach stored state:

- `<sessionId>:turn:<n>`
- `<nativeTurnId>:<kind>:<n>` and `<nativeTurnId>:<kind>:message:<id>`
- `<sessionId>:tool:<toolCallId>`
- `<nativeTurnId>:plan:<enc planId>`
- `acp-step-<n>`
- `<nativeTurnId>:notice:<n>`
- `<nativeTurnId>:approval:<toolCallId>`
- `<nativeTurnId>:elicitation:<n>`
- `<nativeTurnId>:compaction`
- `<nativeTurnId>:unsupported:<type>`
- `<nativeTurnId>:requires-action`
- `acp-compaction:<id>`
- `acp-agent-terminal:<id>`
- `<nativeTaskId>:prompt`, `:child-root` and `:message:<id>`
- `terminal-failure:<providerTurnId>`

All except the plan-step ids are wrapped in `provider-instance:<enc instanceId>:` before derivation when item identity version 2 is on, and every fresh session sets version 2 (2751).

## 21. The named cases against the code

| Case | Frames | What the code does |
|---|---|---|
| `message_steering` | see section 14 | Registry: interrupt and restart. fx: steer prompt. Kiro: `_session/steer`. |
| `queued_turn` | prompt 1 completes, then prompt 2 | The second turn is queued by orchestration. The adapter only sees two `startTurn` calls; there is no adapter-side queue. |
| `turn_interrupt` | prompt, `session/cancel`, `cancelled` | Section 17. |
| `stop_background_work_after_failed_turn` | tool `pending`, then `in_progress`, then prompt error -32603 | Section 17. The turn fails, the tool stays running, and Stop hits the mismatch path. |
| `stop_background_work_after_release` | same frames, with the clock advanced 31 min until the session is released | Same adapter behaviour. The difference is in orchestration's session release, which I did not trace. |
| `malformed_session_update` | a `usage_update` with `cost` but no `used` or `size`, then valid text and a valid usage | The malformed update fails decoding and is dropped (section 3.3); no tool row results. The later valid `usage_update` sets context usage. |
| `acp_elicitation`, `acp_titled_multiselect` | `elicitation/create`, then the response | Section 13.3. |

The registry replay agent's session id differs between scenarios: `grok-replay-session-1` and `registry-replay-session-1`. Ids are derived from whatever the agent returns.

## 22. The replay agents

**`apps/server/scripts/acp-replay-agent.ts`** (1–329) is used by every ACP recording.

How it is launched:

- The testkits (`AcpAdapterV2.testkit.ts`, `AcpRegistryAdapterV2.testkit.ts`, `FxAdapterV2.testkit.ts`, `KiroAdapterV2.testkit.ts`) spawn it as `process.execPath --experimental-strip-types acp-replay-agent.ts`.
- Its environment is `T3_ACP_REPLAY_TRANSCRIPT_PATH` (or `T3_ACP_REPLAY_TRANSCRIPT` in base64), `T3_ACP_REPLAY_STATUS_PATH` and `T3_ACP_REPLAY_WORKSPACE`.
- The shared runtime factory in `AcpAdapterV2.testkit.ts` (200–250), which all three drivers use, builds `AcpSessionRuntime` from the adapter's runtime input plus the spawn and `authMethodId: "replay"`. fx adds `cancelBehavior: "wait-for-prompt"`.

How it works:

- **Matching.**
  - `"<any>"` matches any value.
  - A string containing `<any>` matches its other parts as ordered substrings.
  - `<workspace>` is expanded.
  - Arrays must have equal length.
  - **Objects must have exactly the recorded key set, in any order.**

  So an outbound frame with one extra optional key fails, and key order never matters.
- **Ids.** Requests from the agent get ids 1, 2, 3 and so on, plus a `headers: []` field. Responses to the client's requests are paired first in, first out per method.
- **Progress.** After each matched outbound frame it emits every inbound frame up to the next expected one. It writes a status file atomically. A `runtime_exit` in the middle of a transcript lets a respawned agent continue from the cursor.
- **Mismatch.** It writes `ACP replay mismatch: …` to stderr, exits 1, and answers a pending request with -32603 `ACP replay frame mismatch`.
- **Completeness.** At session close `assertComplete` requires the cursor to equal the total. Otherwise it fails with `ACP replay did not consume all frames for <scenario>`.

**`apps/server/scripts/dev-replay-agent.ts`** (read 1–80 and 285–392) is a different program and is not used by the recordings.

- `seedDevReplayInstance` (`apps/server/src/provider/ProviderInstanceRegistryHydration.ts` 88–127) installs it as the `devReplay` acpRegistry instance on dev servers.
- It plays registry transcripts with simulated streaming and does not check the client's frames.
- Each scenario is a "model", switched with `session/set_model`.
- It answers `initialize` with `protocolVersion: 1` and `authMethods: []`, and answers `authenticate` and `session/set_mode` with `{}`.

Whether the end-to-end scenarios use it depends on how they start the server. I did not confirm it from the scenario code.

## 23. Recordings that show what the code did not explain

- **Stored turn-item ordinals** (section 7.2) and the **`turnTokenUsage` key order** (section 12.2) differ from what the adapter emits. Both are transformed by ingestion, which this note did not read.
- **The `interrupted` command row after Stop** in the two `stop_background_work_*` cases is not produced by the adapter (section 17).

Everything else checked matched the code:

- frame order and params;
- turn and item ids;
- `nativeTurnRef` strength (weak for registry and fx, strong for kiro from `user_message_id_assigned`);
- failure shapes;
- elicitation ids;
- `session/close` at the end for fx and kiro.

## 24. Corrections to note 09

- "ACP registry transcripts: there are 12 of them" is wrong. There are 13 registry recordings, plus 11 fx and 16 kiro, so 40 ACP recordings in all, and every one is replayed by `acp-replay-agent.ts`.
- On default client capabilities, note 09 says `elicitation` is sent only when a flavor provides it. That is true of `AcpSessionRuntime` alone. The adapter always passes `elicitation: {form: {}}` (and `url` with `onUrlElicitation`), and sets `fs` and `terminal` from the flavor's client file system and terminals. `clientInfo` is `{name: "t3-code", version: "0.0.0"}`.
- Note 09 says a rollback is "a fresh session plus replayed history". The adapter's rollback starts a new process and a new session and returns `messages: []`. If history is replayed, orchestration does it; that was not traced.
- Note 09's body map gives `configureSession` as 9983–10364. It is 9990–10283, and 10283–10528 is the provider session record and the turn-end helpers.
- Note 09 does not say which generation the recordings use. All 40 negotiate v1, so the v2 paths (prompt completion on `state_update`, `auth/login`, `session/resume` for load) have no recording.
- Note 09's open question 5, the ACP `finalizeTurn`, is answered in section 12.2.

## 25. Coverage of the adapter by the recordings

These are code lines marked in `verifier/coverage/` for any recording, out of all code lines in the range. adapter.ts has 11,477 code lines; 5,339 ran and 6,138 never ran.

| Range | Part | Ran |
|---|---|---|
| 1–2670 | helpers | 61% |
| 2671–3870 | `openSession` setup | 53% |
| 3870–4300 | text | 55% |
| 4300–5258 | tool and subagent helpers, transcripts | 37% |
| 5258–5625 | `emitSubagent` | 91% |
| 5625–5975 | native children | 7% |
| 5974–6830 | `emitTool` | 30% |
| 6819–7607 | plans, history, continuation | 33% |
| 7607–8153 | `handleSessionUpdate` | 29% |
| 8164–8472 | approvals and user input | 97% |
| 8472–9077 | the notification pipeline | 21% |
| 9077–9593 | permission and elicitation handlers | 47% |
| 9593–9826 | spawn and replacement | 21% (replacement: 0%) |
| 9826–9990 | initial start and activation | 32% (activation: 0%) |
| 9990–10283 | `configureSession` | 50% |
| 10528–10770 | `finalizeTurn` | 72% |
| 10770–10960 | deferred finalize, hold, watchdog | 6% |
| 11165–11500 | `followPrompt` | 50% |
| 11500–11965 | `startTurn` | 62% (continuation turns: 4%) |
| 11965–12245 | `steerWithPrompt` | 47%, fx only |
| 12680–13060 | `interruptTurn` | 30% |
| 13125–13185 | `readThreadSnapshot` | 0% |
| 13190–13245 | `rollbackThread` | 3% (entry lines only) |
| 13246–13335 | `forkThread` | 76%, kiro |

Parts no recording reaches:

- session load and resume;
- the replacement runtime;
- rollback and snapshots;
- the inactivity watchdog;
- the post-settle hold;
- continuation turns;
- transcript followers;
- native child sessions;
- the hard-restart and close-based interrupts;
- runtime restart after termination;
- images, MCP and the client file system.

All of these are described from code only.

## 26. Coverage: exactly what was read

**Read in full, line by line:**

- `packages/provider-acp/src/server/adapter.ts` 1–13352.
- `packages/provider-acp-registry/src/server/adapter.ts` 1–487.
- `packages/provider-fx/src/server/adapter.ts` 1–311 and `acpSupport.ts` 1–372.
- `packages/provider-kiro/src/server/adapter.ts` 1–653 and `acpSupport.ts` 1–151.
- `apps/server/scripts/acp-replay-agent.ts` 1–329.
- `apps/server/src/orchestration-v2/Adapters/AcpAdapterV2.testkit.ts` and `AcpRegistryAdapterV2.testkit.ts`.
- `packages/effect-acp/src/compat.ts` 1–461.

**Read in part:**

- `AcpSessionRuntime.ts`: 88–181, 1088–1260, 1282–1384, 1405–1430, 1795–1935, 2280–2620 and 2620–3060. Not read: the process-tree, cgroup and Windows teardown code (190–1087), and the session-load replay internals (2013–2280).
- `runtimeModel.ts`: 228–330, 975–1001, 1465–1510 and 1610–1876. Other helpers were read only at their call sites.
- `packages/effect-acp/src/client.ts`: 585–730, 1095–1330 and 1383–1391. `protocol.ts`: 100–125 and 680–712.
- `apps/server/scripts/dev-replay-agent.ts`: 1–80 and 285–392.
- `apps/server/src/provider/ProviderInstanceRegistryHydration.ts`: 85–127.
- `KiroAdapterV2.testkit.ts` and `FxAdapterV2.testkit.ts`: the launch parts.
- `apps/server/src/orchestration-v2/TurnItemPositionStore.ts`: 40–120.
- All 40 transcripts, outlined frame by frame. Of the projections in `verifier/expected/`, I queried `simple` (all three drivers), `acp_titled_multiselect` and the two `stop_background_work_*` cases.

**Not read:**

- `clientPolicy.ts`, `elicitationForm.ts`, `sessionConfig.ts`, `clientTerminals.ts`, `mcpOverAcpBridge.ts`, `nativeLogging.ts`, `stderr.ts`. They were read only where the adapter calls them.
- `packages/effect-acp/scripts/generate.ts`, `rpc.ts`, `agent.ts`, `errors.ts` and the generated schemas.
- `packages/provider-core`: `orchestrationInstructions` and `runtimeInstructions` (the prompt text itself), `subagentProjection`, `IdAllocator`, `failure`.
- `AntigravityAdapterV2.ts` and the registry's `AcpRegistrySupport.ts`, `driver.ts` and `probe.ts`.
- Orchestration's ingestion of the adapter's events.

**Not confirmed:**

- How ingestion turns the adapter's item ordinals and payload key order into what is stored.
- Who writes the `interrupted` tool row after Stop in the `stop_background_work_*` cases.
- Whether the end-to-end scenarios use `dev-replay-agent.ts`.
- All v2 behaviour, which no recording exercises.

## 27. ACP registry settings

- The registry catalog owns search and preparation. Preparation selects a distribution for the current host, installs it under the agent and version, and reuses an existing installation. Compare binary, npm, and uv preparation with a loopback registry and fixture installers; do not install real agents for this check.
- Provider instance mutations belong to server settings. ACP management uses the selected instance's configuration and a short-lived connection; `initialize` supplies capabilities for provider configuration, native sessions, and logout. Native history comes from `session/load` updates rather than from issuing a prompt.
- URL authentication is an ACP elicitation. The runtime coordinator exposes a pending action in provider status and accepts it only for the matching instance and elicitation ID. Accepting the RPC acknowledges the consent, not successful authentication with the provider.
- Sources: `apps/server/src/ws.ts`, `apps/server/src/serverSettings.ts`, `apps/server/src/provider/AcpRegistrySessions.ts`, `apps/server/src/project/AgentSessionImporter.ts`, and `packages/provider-acp-registry/src/server/{AcpRegistrySupport,probe,AcpRegistryRuntimeCoordinator}.ts`.

## 28. Antigravity

Read `apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts`, `apps/server/src/provider/AntigravityAuth.ts`, and the corresponding sections of `Drivers/AntigravityDriver.ts`, `antigravityAuthSupport.ts`, and `acp/AntigravityAcpSupport.ts`.

- The adapter reports the driver `antigravity` and the prompt harness `Antigravity`. The driver chooses an `agy` installation (or the configured `binaryPath`). A provider instance's profile is `stateDir/providers/antigravity/<hex-sha256(instanceId)>`: it is not the user's generic `~/.gemini`. The command is `agy acp --gemini-dir <profile> --app-data-dir antigravity-acp` with `GEMINI_HOME` set to the profile. The last argument must be relative: agy joins it beneath `--gemini-dir`. The profile holds provider-owned auth and session files. The driver deliberately clears inherited Google auth variables before supplying the selected method's credentials; for personal OAuth, it also sets an SSH marker to avoid the shared OS keyring.
- POSIX provider PATH comes from the user's interactive login shell (`os-jank.ts:196–255`, `packages/shared/src/shell.ts:182–242,282–347,388–425`). The login shell's entries precede inherited entries without duplicates, and its mise and fnm metadata follows the new PATH. Independently of the thread's child environment, the driver selects the executable using the provider environment (`AntigravityDriver.ts:623–633`).
- `AntigravityAuth` tracks the processes started by the instance and serializes start with sign-in, sign-out and cancellation. The interactive controller scopes the URL and flow ID to the initiating server session, stops the instance's processes when changing credentials, and never treats the ACP chat process as the sign-in flow. The driver's personal Google flow runs the CLI with `--login` and takes a pasted authorization code because `agy acp` ignores T3's browser helper during personal OAuth. Other methods use the appropriate ACP auth flow. Conversational startup sends the configured `authenticate` request eagerly (default `oauth-personal`), before `session/new` or `session/resume`. `-32000` and an internal error beginning `No browser is available here` signify that sign-in is required. A missing sign-in is not grounds to switch methods, profiles or providers.
- `prepareAntigravityProfile` (`antigravityAuthSupport.ts`) verifies the Node browser helper with a stderr-only preflight, writes the selected `auth.type` and optional GCP settings, and links the Unix user's rules, skills and MCP config from `.gemini` without importing credentials or hooks. Its Linux CA fallback only applies when neither `SSL_CERT_FILE` nor `SSL_CERT_DIR` is set. Preparation uses the provider environment; `buildAntigravityAcpSpawnInput` then applies the same auth-variable filtering to the child environment, which can include thread overrides.
- `AntigravityDriver.makeDisposableRuntime` registers `acp/AntigravitySessionFiles.ts` cleanup before creating the runtime, and records the native ID only after `start()` returns. After shutdown the cleanup accepts a v4 UUID with the exact temporary cwd in its legacy `.meta` sidecar, or verifies every recorded workspace against that cwd in the newer `trajectory_metadata_blob` SQLite row. It deletes only the matching conversation database family, brain directory and annotation file.
- Enterprise OAuth does not use `--login`: `AntigravityDriver.ts:825–850,935–945` selects the ACP path, and `AntigravityAuth.ts:296–321,498–542` publishes a browser interaction and can forward a matching Google reply to the advertised loopback origin. `antigravityCallback.ts` validates the path, state and query, then makes one direct GET, without redirects or proxies. Sign-out initializes a fresh ACP process, checks `agentCapabilities.auth.logout`, sends `logout` without authenticating, and clears the account's discovered metadata (`AntigravityAuth.ts:592–662`, `AntigravityProvider.ts:644–676`).
- The logout capability can be an object (`acp/AcpJsonRpcConnection.test.ts:924`); it is not restricted to the literal `true`. `AntigravityAuth.ts:235–273,338–340,609–617` registers each owned runtime and interrupts startup before stopping it for account changes. A successful session or model refresh outside the flow clears `failed` and `cancelled` snapshots only when setup is idle (`AntigravityAuth.ts:715–721`, `AntigravityDriver.ts:908,1165`).
- `ProviderTurnStartService.ts:946–1045` intercepts a plain `/logout` before opening a native turn. It targets the last root native provider even after a model selection change. With no native history it uses the run's provider. `ProviderAuthService.ts:308–331` refuses agent and scheduled senders; an attachment or nonmatching command leaves the prompt alone.
- The runtime identifies itself as `t3-code`, title `T3 Code`, with the upstream server version, advertises client file reads but not writes or terminals, and prefers `session/resume` so it does not reproject historical tools. The agent can advertise a system-prompt append extension under `agentCapabilities._meta.antigravity.systemPrompt.append`; if true `session/new`/`session/resume` carry the PR-linking instructions in `_meta.antigravity.systemPrompt.append`. Otherwise they ride on the prompt. Agents from 1.5.0 can use a concurrent `session/prompt` to steer a live prompt without cancelling its subagents.
- Selection reads the `model` config option, accepting grouped choices and legacy model-family IDs. `antigravity-default` takes the instance default or the native current choice. Native permission mode names are `yolo`, `auto_edit`, `auto`, and `default`; the CLI only offers some of them. When it cannot apply the requested mode upstream keeps the default and maintains the current permission policy at the ACP callback boundary. In `auto`, agy has already reviewed a request, so one it still sends normally needs a user answer.
- `buildAntigravityPrompt` validates every saved path, even for path-only inputs. With the matching prompt capabilities, it sends BMP/JPEG/PNG/WebP as `image`, supported audio as `audio`, valid UTF-8/UTF-16 text without NULs as embedded `resource`, and PDF as `resource_link`. Folded pastes and unsupported files stay path-only. The limits are 10 MiB per native image, 20 MiB per native audio file, 1 MiB per embedded text file and 50 MiB total (including linked PDFs). Oversize files stay path-only, but an oversize native image fails the prompt. The ACP adapter wraps invalid paths, unreadable files and limit errors as `Failed to build ACP attachment prompt` with the original ACP invalid-params error in its payload.
- Several extensions have no tape: normalization and repair of tool updates (including client reads and Update Steps), native attachment blocks, tool and subagent work that outlives the prompt, wake-ups without a prompt response, and session-file evidence of outcomes and executed models. Upstream wires these through `AntigravityProtocol`, `AntigravityChildWork`, and `AntigravityTurnOutcome`. The profile's MCP toolbox is checked once per runtime before sending the first prompt; use HTTP when available and defer optional T3 tools through the proxy.
- `adapter.ts:10072–10100` checks picked synthetic and native mode options against the lower of the Antigravity thread mode and the managed ceiling. `AntigravityDriver.ts:761–766` applies the forward CLI mapping only to `setMode`, not to direct `setConfigOption` calls. `AcpSessionRuntime.ts:2986–3013` skips a write on the reported mode state even after a direct config write; a config response alone does not update that mode state.
- `adapter.ts:384–436,10366–10397,10633–10649,11210–11212` adds usage from prompt responses before settlement, includes Gemini cache reads in input, and reports the executed model on the settled turn and its usage. `AntigravityChildWork.ts:1574–1617` reads at most 256 KiB of the managed transcript from newest to oldest and stops at user input rather than borrowing a model from an older turn.
- `AntigravityAdapterV2.ts:128–150` also projects native child launches directly from ACP `tool_call` and `tool_call_update`, not only from disk. `completed` on the launch call means the spawn finished, so the child is still `running`; `pending` and `failed` are preserved. The generic adapter creates an app thread and launch prompt even without a native child session; the provider thread appears once the native session is known (`adapter.ts:5258–5462`). MCP lookalikes remain ordinary tools.
- `AntigravityChildWork.ts:1234–1321,1772–1823` recovers detached `invoke_subagent` launches by matching the parent's subagent records to launch messages in the child's inbox. Parent inbox reports (including system idle notices) end that work unless a newer parent instruction follows. `:1656–1767` prefers the live roster for known swarm workers, which can post parent inbox messages while still working. `:1408–1474` accepts multiple detached children for one tool call only for a swarm batch and orders them by numeric role label. `:1082–1146` reads bounded child transcript tails, prefixes item IDs with the child conversation ID and merges batch entries by timestamp. The generic ACP adapter holds the parent turn open on confirmed background work. The upstream `AntigravityAdapterV2.test.ts` cases at `:3098` and `:3158` cover inbox reporting and the live typed transcript. talia checks the single-child report and compares swarm launch metadata, roster precedence and batch association against the pinned upstream code.
- `AntigravityChildWork.ts:139–363,945–997,1023–1061` falls back to the read-only conversation database only when neither a detached launch record nor a known child session resolves. The planner step must identify one `invoke_subagent` call, or an opaque task ID must match unique launch text not claimed by siblings. Unsupported rows and unproven matches do not contribute a child. A SQLite log URI must resolve to the child's own managed transcript.
- `adapter.ts:2381–2385,5119–5256,10761–10791` gives the child transcript follower 1/2/5 second polling delays, a separate finite trailer if an idle child's transcript has not ended in a reply, and root finalization its own 3 second quiet deadline (2 minutes if a reply is open). For an otherwise quiet root, an unread high-priority inbox message or system-message transcript tail can keep the turn open after `session/prompt` returns (`AntigravityChildWork.ts:1489–1571,1628–1654`).
- The Plan lifecycle uses the generic ACP configuration path (`adapter.ts:10182–10269`); Antigravity sets policy mode but supplies no `unsetOptionDefaults`. The policy mode takes precedence over restoring the saved permission choice on leaving Plan. `AcpSessionRuntime.ts:2984–3013,3110–3142` falls back to config ID `mode` when neither mode form exists, and mode-only notifications also update the mode select's current value.
- `adapter.ts:2171–2197,7635–7654,11380–11415` keeps a deferred reply's open state across the prompt response. Nonempty full messages and thoughts, tool calls and parsed plans open a reply; `usage_update` closes it. A prompt response can still finish immediately when there is neither deferred work nor an unread reply in the managed session files.
- `acp/AntigravityClientFiles.ts:9–112` checks canonical workspace containment before file status and preserves the distinction between an inside missing file and an outside path. `AntigravityProtocol.ts:405–483,625–676` matches client read attempts in request order and converts the `update_steps` checklist into a legacy ACP plan notification.
- The inactivity watchdog gives the outcome check 5 s before retiring a silent prompt (`adapter.ts:10875–10912`). An error step takes the place of the generic inactivity failure. A completed planner step lets the turn succeed even though `session/prompt` never answered. Quota reset timestamps can still be used, but a relative delay has no time anchor after inactivity and is not reported (`AntigravityTurnOutcome.ts:387–402`).
