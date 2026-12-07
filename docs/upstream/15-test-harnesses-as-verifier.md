# Upstream test harnesses as the verifier: replay fixtures and end-to-end scenarios
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: the orchestrator replay testkit and fixture registry in `apps/server/src/orchestration-v2/testkit/` (fixtures `index.ts` and `shared.ts` in full), the per-provider replay-fixture tests and the Codex/ACP/AcpRegistry/Kiro/Fx adapter testkits, `packages/provider-core/src/server/IdAllocator.ts`, `packages/provider-testing` (replay helpers), `packages/effect-codex-app-server/src/replay.ts` (all 583 lines), `apps/server/scripts/acp-replay-agent.ts` (329 lines) and `dev-replay-agent.ts` (392 lines), `packages/contracts/src/orchestrationV2.ts` lines 5387–5431, `apps/server/src/provider/ProviderInstanceRegistryHydration.ts` lines 89–128, server CLI files (partial), `scripts/e2e.config.ts`, `scripts/scenarios/{start-app,t3,t3-mobile,second-server,shell}.ts`, 29 of 389 scenario files, `.github/workflows/ci.yml`, the testing, performance, scripts and development docs. The full list is in "What was read" at the end.
- Pass: first pass

The target is a Rust rewrite of the T3 Code server that stays wire-compatible with the existing TypeScript clients. This note asks whether the upstream test harnesses can serve as an independent verifier, in two ways:

- **(a) Replay fixtures.** Run the TS replay harness once, dump each fixture's inputs and resulting state as JSON, and require the Rust server to reproduce that state.
- **(b) E2E scenarios.** Run the upstream scenarios unchanged against a Rust server, using the free "Replay (dev)" agent.

Nothing was run; dependencies were not installed. Every statement comes from reading code unless it is marked **(inferred)**.

## 1. Summary

- **(a) Replay fixtures are feasible, but not as a plain "dump input and state, then compare JSON" step.**
  - There is one central registry: `ORCHESTRATOR_REPLAY_FIXTURES`, 95 entries with 150 provider variants.
  - The harness runs the real orchestrator, real in-memory SQLite and real git checkpoints. It drives them through each adapter's native protocol boundary from NDJSON transcripts.
  - Writing a dump script in TS is easy. The hard part is the other side: Rust only reproduces the state if it reimplements each provider adapter and consumes the same transcripts.
  - Byte equality is impossible: IDs come from a seeded PRNG whose draw order depends on fiber scheduling, and git SHAs and temp paths are real. A normalisation layer and a semantic comparison are required.
  - **Verdict:** feasible for the ACP family (fx, kiro, acpRegistry) and Codex app-server first, 65 variants (40 ACP + 25 Codex). Claude, Cursor, OpenCode, Pi and Muse wait until Rust has those adapters.
- **(b) E2E scenarios are feasible only once Rust provides a large surface, and the binary cannot simply be swapped.**
  - The server starts through a chain: `scripts/scenarios/start-app.ts` → `scripts/dev-runner.ts dev:server` → `vp run --filter=t3 dev` → `apps/server/scripts/dev.ts` → `node src/bin.ts`.
  - Scenarios also call the TS CLI (`node apps/server/src/bin.ts …`) directly, and that CLI writes straight into the server's SQLite and secret store.
  - **Verdict:** feasible after Rust ships HTTP and WS RPC, auth, `/mcp`, the settings file, and either a CLI-compatible database or a Rust CLI. The launch chain also has to be patched. Expect roughly 35–45% of the 389 scenarios to pass at a "core" milestone **(inferred)**.
- **The Replay (dev) agent is a standalone Node ACP stdio agent.** The server registers it as an `acpRegistry` instance with `source:"local"` only when a dev URL is set. Rust needs a generic ACP client and the same seeding rule; nothing replay-specific.
- **Scenarios do not run in CI.** They use one worker, a 300 s timeout per test and Chromium through playwright-core; iOS also needs Simlock. The replay fixtures do run in CI, under vitest in the 8-shard `test_server` job.
- **Recommendation:** a three-tier verifier (section 12):
  1. normalised replay-fixture snapshots for the ACP and Codex families;
  2. ported semantic assertion helpers;
  3. a curated whitelist of web scenarios run against Rust behind a patched `start-app`.

## 2. Replay harness mechanics

### 2.1 Entry points

**`apps/server/src/orchestration-v2/testkit/ProviderReplayHarness.ts` (670 lines, read fully)**

- `makeReplayServerConfig(scenario)` creates a temp baseDir with `userdata/` and `logs/`, `dbPath = state.sqlite`, `mode:"web"` and `port:0`.
- `runOrchestratorV2ProviderReplayScenario(scenario, harness, options)` does three things:
  - builds a replay gate from the scenario's `release_replay_gate*` steps;
  - runs `runOrchestratorV2Scenario` under `layerProviderReplay`;
  - attaches `commandOutput` from `CommandOutputRecorder.snapshot`.
- The cwd in RuntimePolicy comes from `checkpointWorkspace`, which is a real temp git repository.
- Options:
  - `runContinuationWorker` (ProviderContinuationService);
  - `recoverOnStartup` (ProviderRuntimeRecoveryService);
  - `recoverDelegatedTasks`, which runs before the daemon starts.

### 2.2 Real versus faked in a replay run

`layerWithRegistry` in `ProviderReplayHarness.ts` decides this.

| Real | Mocked or stubbed |
|---|---|
| SQLite (`SqlitePersistence.layerMemory` by default) | ProviderInstanceRegistry: `getInstance` returns `undefined` |
| EventStore, ProjectionStore, ProjectStore, CommandReceiptStore | GitVcsDriver inside WorkspaceFolders |
| EffectOutbox plus the EffectWorker daemon | ProviderAuthService: `tryHandlePromptCommand` returns `false` |
| TurnItemPositionStore, EventSink | ThreadWorktreeRestore (no-ops) |
| ProviderEventIngestor, ProviderSessionManager (`configureMcp:false`) | ThreadTitleRegenerationService (no-op) |
| RunExecutionService, ProviderTurnStart and ProviderTurnControl, RuntimeRequestService | McpAppModelContext (empty), McpSessionRegistryTestkit |
| CheckpointStore, CheckpointService, Rollback and Capture on the real `GitVcsDriver` and `VcsProcess` | ProviderTurnStartServiceTestkit |
| Orchestrator, ContextHandoffService, ThreadForkService | ServerSettings: `layerTest({responseStreamingMode:"turn"})` |

### 2.3 Scenario runner

**`testkit/OrchestratorScenario.ts` (807 lines, read fully)**

**Step types**

- Dispatch and clock:
  - `dispatch`, with an optional await or key;
  - `advance_clock`, optionally with `awaitProviderSessionRelease`.
- Waiting:
  - `await` and `await_all`;
  - `await_thread_idle` and `await_no_background_work`;
  - `await_run_steerable`, `await_run_status` and `await_run_turn_item`.
- Run and gate control:
  - `finish_held_run`;
  - `release_replay_gate_after_waiting` and `release_replay_gate`.
- Capture and interaction:
  - `capture_shell_snapshot`;
  - `respond_to_next_runtime_request`.

**Wait behaviour**

- Waits poll projections with `setImmediate`, up to 10,000 attempts or a 60 s `performance.now()` deadline. That deadline is wall-clock time, not TestClock time.
- `hasActiveRun` counts a run as active when its status is preparing, queued, starting, running or waiting. It also counts a completed run whose `checkpointId === null`.

**Special steps**

- `respond_to_next_runtime_request` finds the pending request. It then filters `answers` down to that request's question ids, because fixture inputs are shared across providers.
- `finish_held_run` waits on `gate.waitForFinishArmed`, then calls `TestClock.adjust(debounce)`.

**Result**

```ts
{ storedEvents; domainEvents;
  projections: Map<ThreadId, OrchestrationV2ThreadProjection>;
  shellSnapshot; capturedShellSnapshots: Map<string, ShellSnapshot>;
  commandOutput?: Map<TurnItemId, { chunks; output: TerminalOutputState }> }
```

- `storedEvents` come from the observed `streamStoredEvents`, sorted by sequence.
- `projections` cover the scenario's thread ids plus every thread in the shell snapshot.

### 2.4 Fixture pipeline

**`testkit/ProviderReplayFixtures.ts` (231 lines, read fully)**

`DRIVERS_WITH_REPLAY_FIXTURE_FILES` lists acpRegistry, claudeAgent, codex, cursor, fx, kiro, muse, opencode and pi.

`runFixtureProvider` runs these steps:

1. Read the transcript.
2. Apply the optional `transformTranscript`.
3. Truncate with `transcriptEntriesThroughLabel`.
4. Call `materializeReplayTranscriptRuntimeInstructions`.
5. Call `buildInput()`.
6. Call `checkpointWorkspace(fixtureName, workspaceFiles)`.
7. Apply the optional `materializeWorkspace`, then `decodeTranscript`.
8. Call `materializeFixtureInput` under `IdAllocator.layer` and `provideDeterministicTestRuntime`.
9. Run the scenario with `provideDeterministicTestRuntime`.
10. Call `assertOutput(result, transcript)` and `assertProviderNativeSubagentRootTurns`.

Shared checks run on every fixture:

- `expectedAbsentWorkspacePaths`;
- no streaming assistant events persisted;
- the latest run's `modelSelection`;
- completed threads keep a "ready" thread-start checkpoint (`ordinalWithinScope 0`, `appRunOrdinal null`).

Exports: `runReplayFixture`, `findReplayFixture`, `itRunsReplayFixtures(driver, run)` (uses `it.effect.each`) and `readReplayFixtureTranscript`.

### 2.5 Small testkit files (read fully)

- **`DeterministicRuntime.ts`**: `TestClock.layer()` plus `Random.withSeed(0x12345678)`.
- **`CommandOutputRecorder.ts`**: wraps `CommandOutputHub.append` and records chunks per item id.
- **`ProjectionReplay.ts`**: a test oracle that `verify`s and `rebuild`s projections from an unpruned event log. It names the tables `orchestration_events`, `orchestration_v2_projection_*` and `orchestration_v2_turn_item_positions`.

### 2.6 Injection boundary per provider

| Driver | Boundary | Source |
|---|---|---|
| codex | `CodexReplay.makeReplayDriver(transcript, {beforeEmitInbound})` from `packages/effect-codex-app-server/src/replay.ts`, injected through `CodexAppServerClientFactory` as an in-process `Stdio`; the real JSON-RPC client runs on top. `withCodexReplayChildMetadata` intercepts `thread/read` and `thread/resume` for child threads | `CodexAdapterV2.testkit.ts` (read fully) |
| fx, kiro, acpRegistry | `makeAcpReplayRuntime` spawns a real child process, `node --experimental-strip-types apps/server/scripts/acp-replay-agent.ts`. Env: `T3_ACP_REPLAY_TRANSCRIPT_PATH`, `T3_ACP_REPLAY_STATUS_PATH`, `T3_ACP_REPLAY_WORKSPACE`. The gate holds stdout lines. Fx records finish-armed through testHooks | `AcpAdapterV2.testkit.ts`, `AcpRegistryAdapterV2`, `KiroAdapterV2`, `FxAdapterV2` testkits (read fully) |
| claudeAgent | An SDK-level fake (`ClaudeAdapterV2.testkit.ts`, 2866 lines) | grep only **(inferred)** |
| cursor | An SDK-level fake | grep only **(inferred)** |
| opencode, opencode2 | An SSE/SDK fake for v1 and an HTTP fake for v2; the harness is chosen by `transcript.protocol === OPENCODE2_HTTP_PROTOCOL` | test file read; testkits **(inferred)** |
| pi, muse | Process or JSONL fakes | grep only **(inferred)** |

Notes from the per-provider `*ReplayFixtures` test files (all read fully):

- **Codex:** uses `CodexOrchestratorReplayHarness`, workspace materialisation and a `renameRecordedThread` transform. Extra tests cover prompt delivery after Stop and a provider batch-write count of 6.
- **Cursor:** adds a `restart_active` transcript.
- **Fx:** maps `runtimeMode` through `FX_SUPPORTED_RUNTIME_MODES`.
- **Kiro and Pi:** plain.
- **Muse:** uses `materializeMuseReplayWorkspace`.
- **OpenCode:** adds undecodable-event variants.
- **Claude:** adds a read-only refusal test for native subagents and transcript-mutation tests for upstream issue #16486.
- **AcpRegistry:** adds ACP model-write failure tests.

## 3. Transcript format and matching rules

### 3.1 Format

Defined in `packages/contracts/src/orchestrationV2.ts` lines 5387–5431:

```ts
ProviderReplayEntry = Union(
  { type: "expect_outbound", label?, frame: Unknown },
  { type: "emit_inbound",    label?, frame: Unknown, afterMs?: NonNegativeInt },
  { type: "runtime_exit",    status: "success" | "error" | "cancelled", error? })
ProviderReplayTranscript = { provider, protocol, version, scenario, metadata?, entries }
```

- Files are NDJSON. The first line must be the header `{type:"transcript_start", provider, protocol, version, scenario, metadata?}`, as enforced by `packages/provider-testing` `replayTranscript.ts`.
- `materializeReplayTranscriptWorkspace` replaces `<workspace>` in `expect_outbound` frames.

Protocol vocabulary, taken from the "simple" fixtures of each driver:

| Driver | `protocol` | Frames |
|---|---|---|
| claudeAgent | `claude-agent-sdk.query` | outbound `query.open`, `prompt.offer`; inbound SDK messages `system`, `assistant`, `rate_limit_event`, `result`; `runtime_exit` |
| codex | `codex.app-server` | raw JSON-RPC with ids: `initialize`, `initialized`, `config/read`, `thread/start`, `thread/name/set`, `turn/start`, notifications |
| cursor | `cursor-agent-sdk.local` | `agent.open`, `agent.opened`, `run.start`, `run.started`, `interaction.update`, `run.completed`, `agent.close` |
| fx, kiro | `acp.ndjson-jsonrpc` | logical frames `{kind, method, params|result|error}`: `initialize`, `session/new`, `session/set_config_option`, `session/prompt`, `session/update`, `session/close` |
| acpRegistry ("registry") | ACP logical frames | as above; `"<any>"` used in `initialize` params |
| muse | `muse.msp-jsonl` | `host_start`, JSON-RPC `initialize`, `session/start`, `turn/start`, `item/*` |
| opencode | `opencode-sdk.sse` | `event.subscribe`, `session.create`, `session.promptAsync`, `sdk.response`, `sdk.event`, `session.abort`, `session.children`; OpenCode2 uses an HTTP protocol constant |
| pi | `pi.rpc-jsonl` | `process_start`, `get_state`, `prompt`, `agent_start`, … |

### 3.2 ACP matching

**`apps/server/scripts/acp-replay-agent.ts` (329 lines, read fully)**

`matchesExpected` compares strictly and in sequence:

- `"<any>"` matches any value.
- In strings, `<workspace>` is expanded, and an `<any>` inside a string is an ordered substring wildcard.
- Arrays must have the same length.
- Objects must have equal key sets.
- Leaves compare with `Object.is`.

Frames and the protocol loop:

- Frames are logical: `{kind: notification|request|response, method, params?, result?, error?}`.
- JSON-RPC ids are remapped, and responses pair FIFO per method.
- After a matching outbound frame, the following run of `emit_inbound` entries is flushed as one batch.
- `afterMs` is ignored.

Exits and failures:

- A `runtime_exit` mid-transcript ends the process. The next process resumes from the cursor saved in the status file. An `error` status counts as a failure.
- On a mismatch, the agent writes the failure to the status file and answers error `-32603`.
- The test side, `makeAcpReplayCompletenessAssertion`, requires status `cursor == total` and no failure.

### 3.3 Codex matching

**`packages/effect-codex-app-server/src/replay.ts` (583 lines, read fully)**

**Comparison.** `sameFrame` (lines 296–308) normalises both sides with `normalizeReplayFrame`, then `normalizeThreadRequest`, then `stableStringify` (key-sorted, lines 140–152), and compares the strings.

**`normalizeReplayFrame` (lines 167–245)**

- Any string starting with `"Context handoff ("` keeps its header and its `\n\nUser message:\n` tail; the middle becomes `<dynamic-summary>` (lines 154–165).
- `initialize.params.clientInfo.version` becomes `"<ignored>"`.
- In `turn/start` params:
  - `approvalPolicy` is deleted when it is `"never"` or exactly `{granular:{mcp_elicitations:true, request_permissions:false, rules:false, sandbox_approval:false, skill_approval:false}}`;
  - a `sandboxPolicy` with `type:"dangerFullAccess"` is deleted;
  - `collaborationMode.settings.developer_instructions` becomes `"<ignored>"`.

**`normalizeThreadRequest` (lines 258–294)**

- `config/read` drops `params.cwd`.
- `thread/start`, `thread/resume` and `thread/fork` drop `cwd` and `model`.
- `thread/start` also drops `threadSource` when it is `"user"`.
- In `config`, these keys are dropped: `mcp_servers`, any key starting `mcp_servers.`, `shell_environment_policy.set.T3CODE_THREAD_ID`, and every key in `transcript.metadata.recorderThreadConfigKeys`.

**Inbound legacy defaults** (`normalizeLegacyInboundFrame`, lines 310–368)

- Objects that have `modelProvider` and `status` with a string `id` get `sessionId = id` and `projectId = null`.
- `item/started` gets `startedAtMs = 0` and `item/completed` gets `completedAtMs = 0`.
- `*/requestApproval` gets `startedAtMs = 0`.
- `item/tool/requestUserInput` gets `isBlocking = true`.

**Driver loop (lines 435–530)**

- `emit_inbound` calls `beforeEmitInbound` (the gate). It then sleeps `afterMs` with `Effect.sleep`; under TestClock this is presumably virtual time **(inferred)**.
- A `runtime_exit` with status success ends the input stream. Any other status fails with a RuntimeExit error.
- Each outbound frame first drains inbound entries, then must match the current `expect_outbound`. The failure types are Exhausted, UnexpectedOutbound, FrameMismatch and JsonParse.
- The first failure is kept, and termination surfaces it as `CodexAppServerTransportError`.

### 3.4 Other providers (inferred from grep hits only)

- Claude: `stableStringify(normalizeReplayFrame(left)) === stableStringify(normalizeReplayFrame(right))` at `ClaudeAdapterV2.testkit.ts:323`.
- Cursor: `normalizeFrame` plus `stableStringify`, around line 179.
- OpenCode: `"<any>"` or `"<workspace>"` match anything, around line 91.
- Pi and Muse: `PI_REPLAY_ANY` and `MUSE_REPLAY_ANY` constants.

### 3.5 Runtime-instruction rewriting

**`testkit/ReplayRuntimeInstructions.ts` (350 lines, read fully)**

- Applies to cursor, kiro, acpRegistry and fx only.
- Rewrites `expect_outbound` prompt frames to append the `buildRuntimeInstructions({harness, model})` text.
- Tracks delivered notes, compactions, `session/close` and `initialize` resets, slash commands, and cursor `run.start` / `run.resume`.
- **Consequence:** the expected outbound frames depend on TS prompt text. Rust must reproduce it byte for byte, or the verifier must wildcard it.

## 4. Result determinism and needed normalisation

### 4.1 IDs

**`packages/provider-core/src/server/IdAllocator.ts` (read fully)**

- `allocate.*` returns `prefix:parts:uuid`. The UUID comes from Effect `Random` (`randomUuid.ts` uses `Random.nextIntBetween`).
- Seeded kinds: command, event, raw_event, project, thread, message, providerSession, runtimeRequest, contextHandoff, contextTransfer, plan.
- These IDs are deterministic under the seed, but only for a fixed draw order across concurrent fibers. Rust will never reproduce that order.
- Checkpoint scope and checkpoint IDs are fully deterministic.
- `derive.*` IDs are deterministic joins, for example `run:thread:<id>:ordinal:N` and `turn-item:provider:<driver>:native-item:<id>`. Subagent threads use `thread:subagent:<sha256(legacy)[0:16]>`.

### 4.2 Other non-determinism

- **Timestamps** come from TestClock, so they are deterministic within the TS run **(inferred)**.
- **Workspace and commits.** `replayWorkspace.ts` creates a real temp directory and runs `git init` with user "T3 Code Test". It adds `README.md` plus the workspace files and commits "initial". Commit SHAs therefore depend on wall time **(inferred)**, and checkpoint commits likewise.
- **Temp paths** for the baseDir and the workspace are random.
- **Interleaving** depends on scheduling: `setImmediate` polling and 60 s wall-clock deadlines.

### 4.3 Normalisation for a cross-language comparison

1. Rename random-suffix IDs canonically, per kind, by order of first appearance.
2. Replace paths with `<workspace>` and `<base>`.
3. Replace commit SHAs and refs with placeholders.
4. Drop timestamps, or bucket them, unless Rust also injects a clock.
5. Compare projections and shell snapshots rather than the raw event stream, or compare the stream only as per-thread type sequences.
6. Drop provider-native raw-event payloads.

The hand-written `assertOutput`s already work at this level: turn-item type sequences, run statuses, runtime-request kinds, counts, assistant text, and referential integrity. For example, `assertBaseProjection` checks that sequences run 1..n and that stored and domain event ids match.

## 5. Dump script design and blockers

### 5.1 Design (TS side, once per pinned commit)

Write a vitest file next to the existing `*ReplayFixtures.test.ts` files, so it gets the same setup files and Node 26. For each `ORCHESTRATOR_REPLAY_FIXTURES` entry × provider:

1. Pick the harness and options the existing test file uses:
   - Codex: `materializeWorkspace` and the `renameRecordedThread` transform;
   - Muse: `materializeMuseReplayWorkspace`;
   - Fx: the runtimeMode mapping;
   - OpenCode: v1 or v2, chosen by protocol.
2. Call `runReplayFixture`.
3. Encode the result with the contract schemas. That this works rests on the result being made of Effect Schema types **(inferred)**.
4. Normalise as in section 4.3.
5. Write `{fixture, driver, materializedSteps, transcriptAfterRewrite, normalizedResult}` as JSON.

Dump the transcript after the rewrite (runtime instructions, `<workspace>`), so Rust replays exactly what TS saw.

### 5.2 Blockers

1. **Assertions are code, not data.** `assertOutput` is required on every variant, and many share generic helpers. A JSON snapshot loses their tolerance, so either keep the snapshot semantic or port the helpers.
2. **Transforms and rewriting live in TS:** the Codex rename, the Fx mode mapping and runtime instructions.
3. **The boundary is per adapter.** Rust needs equivalent replay drivers for every protocol it supports.
4. **Harness verbs.** Steps such as `await_thread_idle`, `finish_held_run` (TestClock debounce) and gate release need a Rust step runner, or a Rust test API that exposes the same verbs.
5. **Nine fixture directories are outside the registry** and run from bespoke tests (section 6.4).
6. **Nothing can run locally** without installing dependencies. The dump needs a provisioned machine.

## 6. Fixture coverage

### 6.1 Registry structure

Location: `apps/server/src/orchestration-v2/testkit/fixtures/`. The registry `index.ts` has 2004 lines; `shared.ts` has 1507. Both were read fully.

Each entry has this shape:

```ts
{ name, buildInput, providers: [{ driver, transcriptFile, modelSelection,
  runtimePolicyOverride?, runContinuationWorker?, expectedAbsentWorkspacePaths?,
  recordedScenario?, transcriptEntriesThroughLabel?, assertOutput }] }
```

Counts:

- 95 entries and 150 provider variants;
- 101 items in the directory (the `ls` count included `index.ts` and `shared.ts`);
- 161 `.ndjson` files and 121 `*output.ts` files.

| Driver | Variants |
|---|---|
| claudeAgent | 37 |
| codex | 25 |
| opencode | 22 (21 plus one shared `.map` entry used by two fixtures) |
| kiro | 16 |
| acpRegistry | 13 |
| fx | 11 |
| cursor | 10 |
| pi | 8 |
| muse | 8 |

### 6.2 Fixture inputs

From `fixtures/shared.ts`.

**`OrchestratorFixtureInput`** is `{interactionMode?, runtimeMode?, workspaceFiles?, steps}`. The step types are:

- `message`, `queue_message`, `cancel_queued_run`, `steer`, `restart`, `interrupt`, `stop_background_work`;
- `fork`, `rollback`, `set_model`;
- `await_run_status`, `finish_held_run`, `advance_clock`;
- `capture_shell_snapshot`, `release_replay_gate`, `release_replay_gate_after_waiting`;
- `approve_next_runtime_request`, `answer_next_user_input_request`.

**Model selections**

| Driver | Model |
|---|---|
| codex | gpt-6-luna |
| claude | claude-sonnet-4-6 |
| cursor | composer-2.5 |
| muse | muse-spark-1.3-contributor |
| fx | default |
| kiro | claude-haiku-4.5 |
| opencode | openai/gpt-5.4-mini |
| opencode2 | opencode/space-bunny-free |
| pi | openrouter/deepseek/deepseek-v4-flash |
| acpRegistry | default |

**Runtime policies:** READ_ONLY_ON_REQUEST, READ_ONLY_NEVER, WORKSPACE_NEVER and RESTRICTED_GRANULAR.

**`materializeFixtureInput`** turns the steps into commands and scenario steps:

- `thread.create`;
- `message.dispatch` in modes `start_immediately`, `queue_after_active`, `steer_active` and `restart_active`;
- `queued-run.cancel`;
- `run.interrupt`, with `holdQueue` for `stop_background_work`;
- `thread.model-selection.set`, `thread.fork`;
- `checkpoint.rollback` with `restoreFiles:false`.

Further rules:

- A 1 ms `advance_clock` follows every dispatch.
- Background dispatch is chosen from the type of the next step.
- Placeholder requestIds are replaced at run time by `respond_to_next_runtime_request`.

**Assertion helpers:** `assertBaseProjection`, `assertSemanticProjectionIntegrity`, `assertTurnItemTypeSequence`, `assertAssistantTextIncludes`, `assertRuntimeRequestKinds`, `assertNoAcpClientFileOrTerminalRequests` and `assertProviderNativeSubagentRootTurns`.

### 6.3 Grouped list

I did not keep the complete list of 95 names in my notes; the full list is the `name` fields in `fixtures/index.ts`. The groups below come from what I recorded.

**Core** (orchestration semantics every provider shares; candidates for Rust gates):

- `simple`, `multi_turn`, `multi_turn_restart`;
- `tool_call_*`, including `tool_call_read_only_on_request`, approvals and granular policy;
- `acp_elicitation`, `plan_questions`;
- `turn_interrupt*`, `queued_turn`, `queued_cancelled_while_active`, `message_steering`;
- `thread_rollback*`, `provider_thread_resume`;
- `subagent*`, fork, set_model, `codex_model_reroute`;
- `stop_background_work*`, including `stop_background_work_after_release`;
- `command_output_streaming`, `todo_list`, `proposed_plan`, `usage_limit`.

**Optional or provider-specific:**

- `claude_background_*`;
- `kiro_*`, including `kiro_cloud_config`;
- `opencode2_*`, including `opencode2_missing_step_usage`, plus the undecodable-event variants;
- `muse_*`, `fx_*`;
- `pi_compaction`, `web_search`;
- the Claude #16486 transcript-mutation tests and the AcpRegistry model-write failures, which live in test files and are not registry entries.

**Entries that reuse other fixtures:**

- `usage_limit` uses simpleInput.
- `kiro_cloud_config` uses turnInterruptInput with `assertTurnInterruptOutput`.
- `acp_elicitation` uses planQuestionsInput.
- `codex_model_reroute` and `multi_turn_restart` use multiTurnInput.
- `queued_cancelled_while_active` reuses the `queued_turn` transcript through label `"turn/completed"`.
- `stop_background_work_after_release` reuses another transcript.
- `opencode2_missing_step_usage` uses openCode2SimpleInput.

### 6.4 Fixture directories outside the registry

| Directory | Used by |
|---|---|
| `claude_subagent_resume_after_restart` | `OrchestratorReplayRecovery.integration.test.ts` |
| `delegated_task_status` | `mcp/OrchestratorMcpToolkit.integration.test.ts` |
| `kiro_unknown_model` | `KiroAdapterV2.test.ts` |
| `opencode2_fork` | `OpenCode2OrchestratorV2.integration.test.ts` |
| `thread_fork_native`, `thread_fork_native_fork_local_rollback`, `thread_fork_native_prior_turn` | `ThreadFork.integration.test.ts` |
| `thread_merge_back_siblings` | `ThreadMergeBack.integration.test.ts` |

## 7. E2E scenario runner

### 7.1 Config

**`scripts/e2e.config.ts` (read fully)**

- Tests: the glob `scenarios/**/*.e2e.ts`.
- Web target:
  - `web({viewport 1280x800})`, app URL `http://127.0.0.1:0`;
  - readyUrl `/.well-known/t3/environment`;
  - command `node scripts/scenarios/start-app.ts web <T3_HOME=.t3/scenarios> 127.0.0.1 {port}`;
  - cwd is `APP_DIR` (`T3_SCENARIO_APP_DIR`); startupTimeout 300 s.
- iOS target: a Simlock lease, iPhone 18 Pro, bundle `com.t3tools.t3code.dev`, and a Metro readyUrl.
- Run settings: `workers:1`, `timeout 300000`, `assertionTimeout 15000`, video and trace on.
- npm scripts:
  - root `"scenarios": "vp run --filter @t3tools/scripts scenarios"`, which runs `scripts/package.json` `"scenarios": "E2E_TELEMETRY_DISABLED=1 e2e run"`;
  - `"scenarios:prove": "node scripts/prove-scenario.ts"`.

### 7.2 Launch chain

**`scripts/scenarios/start-app.ts` (265 lines, read fully)**

**`prepareHome` (lines 45–84)**

1. Recreates the home directory.
2. Writes two shims into `bin/`:
   - `cursor`, an editor shim that records its arguments to `editor-args.txt`;
   - `no-model`, which exits 1 after printing "scenarios run no model".
3. Writes `userdata/settings.json`:
   - `defaultModelSelection: {instanceId:"devReplay", model:"showcase"}`;
   - `providerInstances`: codex, claudeAgent, cursor, muse, pi, opencode and antigravity, each `enabled:false`;
   - codex gets `config.binaryPath = no-model`.

The comment at lines 27–30 gives the reason: title generation cannot go to an ACP agent and falls back to a real provider, so every real provider is turned off.

**Environment (lines 128–135):** the host env, plus `PATH` with `home/bin` first, `T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD=0`, and `SCENARIO_MACHINE_ENV`:

- `T3CODE_ENVIRONMENT_LABEL=Scenario`;
- `T3CODE_ENVIRONMENT_MACHINE_KIND=laptop`;
- `T3CODE_LINEAR_API_URL=http://127.0.0.1:13997/graphql`.

Children are spawned with `extendEnv:false`.

**Web (lines 145–196)**

1. `origin = http://<host>:<webPort>`.
2. Reserve a server port.
3. `credential` = a UUID repeated twice with dashes removed, written to `home/browser-dev-token` with mode 0600.
4. Start the server: `node scripts/dev-runner.ts dev:server --home-dir H --no-seed --port P --dev-url origin`, with `T3CODE_DEV_ALLOWED_ORIGINS=origin` and `T3CODE_DEV_AUTH_TOKEN=credential`. Lines containing `pairingUrl:` are dropped from its output.
5. Start Vite: `dev-runner.ts dev:web` with the same flags, `-- --host host`, and `T3CODE_PORT_OFFSET = webPort − 5733`.
6. Race the two exit codes against a check that the web server did not bind the other loopback address.

**Mobile (lines 198–229):** the server on `--host 0.0.0.0`, then `npx expo start --dev-client --scheme t3code-dev --lan` in `apps/mobile`.

**Below `dev-runner`.** `dev-runner dev:server` → `vp run --filter=t3 dev` → `apps/server/scripts/dev.ts` (a file watcher) → `node src/bin.ts`. The environment is built by `createDevRunnerEnv`:

- `T3CODE_HOME`, `T3CODE_PORT`, `VITE_DEV_SERVER_URL`;
- `T3CODE_MODE=web`, `T3CODE_NO_BROWSER`, and others.

The Vite dev server proxies `/api`, `/ws` and `/.well-known` to the server, so everything shares one origin.

### 7.3 Seeding and clients

**`scripts/scenarios/t3.ts` (366 lines, read fully)**

**`makeState(home)`**

- `cli(args)` runs `node apps/server/src/bin.ts … --base-dir home`.
- `runtimeState` reads `userdata/server-runtime.json` (`{origin, startedAt}`).
- `connect` calls `cli auth session issue --token-only --label scenario`, then uses `HttpApiClient(EnvironmentHttpApi)` with a Bearer token.
- `project`:
  - creates a temp git repository (branch main, commit "Initial commit");
  - sends `client.projects.mutate({type:"project.create", commandId, projectId, title, workspaceRoot})`;
  - cleanup sends `project.delete` with `force:true`.
- `thread`:
  - runs `cli thread start <project> <first> --title T --provider devReplay --model <model ?? "multi-turn"> --wait --json`;
  - exit codes 0 and 2 are accepted;
  - retries on "is not advertised by provider devReplay";
  - then runs `thread send <id> <msg> --wait --json` for each later message.

**Other helpers**

- `signIn`: `client.auth.browserSession({payload:{credential}})`, then copies the cookies into the browser.
- `environmentId`: GET `/.well-known/t3/environment`.
- `rpcClient`:
  1. a session from the CLI;
  2. POST `/api/auth/websocket-ticket`;
  3. WS `/ws?orchestrationProtocol=<ORCHESTRATION_PROTOCOL_VERSION>&wsTicket=…` with `RpcClient(WsRpcGroup)` and JSON serialisation.
- The `test.extend` fixture `open` navigates to `/<environmentId>/<threadId>`.

**Other helper files (read fully)**

- `t3-mobile.ts`: `cli auth pairing create`, dev client install, deep links.
- `second-server.ts`:
  - starts `node apps/server/src/bin.ts serve --host 127.0.0.1 --port P --base-dir SECOND_HOME --dev-url devUrl`;
  - parses `Token:` from stdout.
- `shell.ts`: the `run` helper and `ScenarioError`.

**The server CLI (partial reads)**

- `apps/server/src/cli/auth.ts`: `runWithEnvironmentAuth` uses `EnvironmentAuth.layerRuntime` = `ServerSecretStore.layer` + `SqlitePersistence.layerCliConfig`. The CLI therefore writes sessions directly into the server's SQLite and secret store.
- `apps/server/src/cli/thread.ts`:
  - `withThreadTools` reads `server-runtime.json`, calls `issueMcpClientSession` in SQLite, and opens an MCP tool session at `<origin>/mcp`;
  - `thread start` calls the tool `t3_thread_launch`;
  - `thread send` calls `t3_thread_send` with mode queue;
  - `--wait` uses `finishRun`.
- `apps/server/src/cli/runningServer.ts`: `serverClient` issues a short-lived session and uses `HttpApiClient`.
- `apps/server/src/cli/config.ts`:
  - the `--dev-url` flag and `VITE_DEV_SERVER_URL`;
  - `T3CODE_DEV_ALLOWED_ORIGINS`;
  - `T3CODE_DEV_AUTH_TOKEN`, at least 32 characters.

### 7.4 What the Rust server must provide

1. `/.well-known/t3/environment`, and `userdata/server-runtime.json` with `{origin, startedAt}`.
2. EnvironmentHttpApi: `auth.browserSession`, `POST /api/auth/websocket-ticket`, `projects.mutate` (`project.create` and `project.delete`).
3. `/ws` Effect RPC (WsRpcGroup, JSON serialisation).
   - Frames: `{_tag:"Request", id, tag, payload}` and `{_tag:"Exit", requestId, exit:{_tag:"Success"|"Failure"}}`. Some scenarios monkey-patch `WebSocket.prototype.send` to fake replies in this format.
   - RPCs seen: `orchestration.dispatchCommand`, `orchestration.subscribeShell`, `subscribeServerConfig`, `server.getSettings`, `server.updateSettings` (with `providerInstanceMutation`), `peerLinks.link`, `pullRequests.detail` and `issues.detail` (faked by some scenarios).
4. `/mcp` with `t3_thread_launch`, `t3_thread_send` and wait/finish.
5. The `settings.json` format, hot-reloaded on change (25 scenarios write it directly), and the providerInstances schema, including custom acpRegistry instances with `source:"local"`.
6. devReplay seeding when a dev URL is set, and a generic ACP stdio client.
7. `T3CODE_DEV_AUTH_TOKEN`, `T3CODE_DEV_ALLOWED_ORIGINS` and the `--dev-url` / `--home-dir` / `--port` / `--base-dir` / `serve` CLI surface.
8. Either a database and secret-store layout the TS CLI can write into, or a Rust CLI with the same commands: `auth session issue`, `auth pairing create`, `thread start`, `thread send`, `thread show --json`, `workflow start`.
9. The feature surface scenarios exercise: git operations, terminals (PTY), file previews, PRs, issues, workflows, scheduled tasks, peer links and so on.

### 7.5 How to swap the binary (design proposal, not upstream behaviour)

- Add an env switch to `start-app.ts`, for example `T3_SCENARIO_SERVER_CMD`. It replaces the `dev:server` child with the Rust binary and keeps `dev:web` (Vite) unchanged.
- Point the hard-coded `apps/server/src/bin.ts` in `t3.ts`, `t3-mobile.ts` and `second-server.ts` at the same switch.
- Test files stay untouched.

## 8. Scenario classification and core pass estimate

**Counts (by grep over `scenarios/`)**

- Files: 389 in total, 381 WEB and 8 IOS; 28,997 lines; the largest is 249 lines.
- Seeding: `t3.project` 378, `t3.thread` 211, no project or thread seeding 11.
- Clients: `rpcClient` 84, `makeState` / `cli` 81, second server 18.
- Settings: `settings.json` writes 25.
- Fakes: forge, fake-CLI or GitHub mentions 48 (`writeFakeCli` 16), `route()` mocks 7.

**Prefix groups:**

- `acp-*` (13), `branch-picker-*`, `terminal-*` (about 23);
- file previews: `notebook-*`, `xlsx-*`, `ods-*`, `odt-*`, `rtf-*`, `markdown-*`;
- `issues-*`, `pull-request*-*`, `theme-*`, `workflow-*`;
- `quoted-thread-search-*`, `thread-title-*`, worktree and `restored-worktree-*`;
- `composer-*`, `voice-*`, `browser-*`, `usage-*`, `mobile-*`.

**Patterns in the 29 sampled scenarios**

- Settings are changed by writing `settings.json` or through `server.updateSettings`.
- Inline ACP agents are registered as acpRegistry local instances.
- Fake servers appear: OpenCode SSE, git hooks, a bare remote.
- Assertions are on DOM text and attributes, sometimes on git or filesystem state.

**Classes (sizes inferred from prefixes and samples)**

| Class | Content | Size | Pass at Rust "core" |
|---|---|---|---|
| A | Thread or chat rendering over devReplay: streaming, markdown, queue, steer, compact, questions, approvals, plans, titles | about 130 | about 70–80% |
| B | Workspace features: git and branch picker, commit and push, worktrees, terminal/PTY, notebook and office previews, search | about 120 | about 30% |
| C | Integrations: issues and PRs via fake CLIs, Linear, peer links and second server, custom ACP agents, OpenCode fake SSE, workflows and scheduling, handoff, usage and cost | about 110 | about 10% |
| D | Mobile or iOS (Simlock) | 8+ | 0% |

All sizes and pass rates are **(inferred)**. The estimated total is roughly 140–170 of 389, or **35–45%**.

## 9. The Replay (dev) agent

**Registration.** `apps/server/src/provider/ProviderInstanceRegistryHydration.ts` lines 89–128, `seedDevReplayInstance`:

- runs only when `config.devUrl` is set (`--dev-url` or `VITE_DEV_SERVER_URL`) and the agent script exists;
- upserts the instance `devReplay` = `{displayName:"Replay (dev)", driver:"acpRegistry", config:{source:"local", commandPath: <node execPath>, commandArgs:[<agentPath>]}}`.

**Behaviour.** `apps/server/scripts/dev-replay-agent.ts` (392 lines, read fully).

The SCENARIOS each appear as a "model":

| Model | Transcript |
|---|---|
| showcase | `dev-replay/showcase_transcript.ndjson` |
| todo-list | `todo_list` registry transcript |
| approval | `tool_call_read_only_on_request` registry transcript |
| question | `acp_elicitation` registry transcript |
| multi-turn | `multi_turn` registry transcript |
| command-output | `dev-replay/command_output` |
| bench-heavy, bench-stream | — |

Playback:

- Each `session/prompt` plays the next recorded turn: the frames after the `expect_outbound` `session/prompt`, up to the `session/prompt` response.
- It replays only these `session/update` kinds: `agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`, `plan`, `plan_update`, `plan_removed`, `session_info_update`, `usage_update`. It also replays the requests `session/request_permission` and `elicitation/create`.
- It does **not** check client frames.

Timing and rewriting:

- Text goes out 3 words at a time every 30 ms; other frames wait 250 ms; recorded delays are capped at 2 s.
- sessionId and toolCallId are rewritten with a random turnKey.
- A rejected permission ends the turn with a failed `tool_call_update`.

It handles `initialize` (protocolVersion 1, loadSession), `session/new`, `session/load` (the models list is SCENARIOS), `session/set_model`, `session/set_mode`, `session/prompt`, `session/close`, `authenticate`, and the `session/cancel` notification.

**For Rust:** a generic ACP stdio client plus the same seeding rule. The agent keeps running under Node.

## 10. Tooling requirements

**Runtimes and package tools**

- Node 26.13.1 (root `package.json` engines) and `packageManager pnpm@12.14.0`.
- `vp` (Vite+) as the task runner.
- `node --experimental-strip-types` for the replay agents; git on PATH.

**Scenarios**

- `@e2e-dev/web` 0.15.5, `@e2e-dev/mobile`, `agent-device`, playwright-core 1.64.1 with Chromium.
- Simlock plus Xcode for iOS.
- Exit codes of `scenarios:prove`: 0 proved, 1 did not prove, 2 app failed to start, 3 failed before its assertion.
- One run at a time per checkout; environment passthrough only through `T3_SCENARIO_INHERIT_ENV` (`docs/internals/15_testing.md`).

**Vitest configuration**

- Root `vite.config.ts`: testTimeout 60 s, `retry 0`, fakeTimers config, setup files `longTempDir`, `providerEnv`, `gitEnv`.
- `apps/server/vite.config.ts`:
  - `fileParallelism:false` and `WeightedShardSequencer`;
  - setup files `gitConfig.setup.ts` and `managedServiceEnv.setup.ts`;
  - hook and test timeouts 120 s.

**CI (`.github/workflows/ci.yml`, read fully)**

- `test_server` runs 8 shards on 4-vCPU Ubuntu with a 20 min timeout: `vp run test:cached -- --shard N/8 --concurrency 4 --uncached transferBudget… wireTransferBenchmark… apps/server`.
- Chromium is installed for server browser integration tests.
- Other jobs time out at 10 min.
- No workflow runs `e2e run`.

**Recorders** (`apps/server/package.json`): codex and claude use **bun**; cursor, pi, fx, kiro and muse use node.

**Performance** (`docs/internals/16_performance-regressions.md`): `report:client`, `report:server` and `report:wire`; client metrics use the replay agent. Wire budgets live in `apps/server/integration/transferBudgetV2.integration.test.ts` and `wireTransferBenchmark.integration.test.ts`, which use real HTTP/SSE/WS handlers. They are candidate black-box suites, but I have not read them.

## 11. Coverage gaps

- **Limits stated in the testing doc:** scenarios cannot cover desktop shell/IPC, Android, provider-specific protocols (replay speaks generic ACP), or timing and performance (`docs/internals/15_testing.md`).
- **What the replay harness mocks:** ProviderInstanceRegistry, auth prompt commands, worktree restore and title generation; it also runs with `configureMcp:false`. The fixtures therefore never exercise:
  - instance hydration;
  - MCP config injection;
  - the WS and HTTP transports;
  - auth;
  - settings reload.
- **No outbound checks in e2e.** The dev agent ignores client frames, so only the fixtures check outbound provider frames.
- **Recovery and restart** are covered only by bespoke suites (`OrchestratorReplayRecovery`, `recoverOnStartup`).
- **No schema-compatibility test.** Nothing checks that the SQLite schema is compatible across implementations.

## 12. Recommended verifier design for the Rust project

1. **Tier 1: fixture snapshots.**
   - Use the TS dump described in section 5.1, with the normalisation from section 4.3.
   - Rust grows a harness with the same step verbs and per-protocol replay drivers:
     - an ACP driver first, porting the `acp-replay-agent.ts` matching;
     - then a Codex driver, porting the `replay.ts` normalisation.
   - Compare projections, shell snapshots and per-thread event-type sequences.
   - Gate on the core list.
2. **Tier 2: ported assertions.** Port the shared assertion helpers (`assertBaseProjection`, `assertSemanticProjectionIntegrity`, the type-sequence checks) as Rust checks. They tolerate harmless semantic drift; full snapshots do not.
3. **Tier 3: e2e whitelist.**
   - Patch `start-app.ts`, `t3.ts` and `second-server.ts` behind one `T3_SCENARIO_SERVER_CMD` switch, plus a CLI switch.
   - Keep Vite and the Node dev-replay agent.
   - Run a curated whitelist, Class A first, and track the pass rate per class.
   - Run it nightly, not on every PR.
4. **Pinning.** Pin every artefact to commit 5c94125ba. Regenerate the dumps whenever the TS runtime-instruction text changes.

## 13. Open questions

- Will Rust reimplement the non-ACP adapters (Claude, Cursor, OpenCode, Pi, Muse)? If not, 85 variants drop out of Tier 1.
- Database and secret-store compatibility with the TS CLI, or a Rust CLI?
- Must prompt frames match the runtime-instruction text byte for byte, or may the verifier wildcard it?
- Snapshot equality at event level, or projection-level equality only?
- Do the result schemas encode cleanly to JSON **(inferred yes)**? Is TestClock time really stable across runs?
- Are the integration wire-budget suites usable as black-box tests against Rust? (Not read.)

## What was read

Paths are relative to the upstream repo root. `testkit/` means `apps/server/src/orchestration-v2/testkit/`.

### Fully

**Docs**

- `docs/internals/15_testing.md`
- `docs/internals/16_performance-regressions.md`
- `docs/internals/17_scripts.md`
- `docs/operations/00_development.md`

**Replay testkit and fixtures**

- `testkit/ProviderReplayHarness.ts`
- `testkit/OrchestratorScenario.ts`
- `testkit/ProviderReplayFixtures.ts`
- `testkit/ReplayRuntimeInstructions.ts`
- `testkit/DeterministicRuntime.ts`
- `testkit/CommandOutputRecorder.ts`
- `testkit/ProjectionReplay.ts`
- `testkit/fixtures/index.ts`
- `testkit/fixtures/shared.ts`

**Provider replay support**

- `packages/provider-core/src/server/IdAllocator.ts`
- `packages/provider-testing`: `replayWorkspace.ts`, `replayTranscript.ts`, `replayGate.ts`, `fakeCli.ts`, `TestProviderHost.ts`
- Adapter testkits: Codex, ACP, AcpRegistry, Kiro, Fx
- All per-provider `*ReplayFixtures` test files
- `packages/effect-codex-app-server/src/replay.ts`
- `apps/server/scripts/acp-replay-agent.ts`
- `apps/server/scripts/dev-replay-agent.ts`

**Scenarios and CI**

- `scripts/e2e.config.ts`
- `scripts/scenarios/start-app.ts`, `t3.ts`, `t3-mobile.ts`, `second-server.ts`, `shell.ts`
- `.github/workflows/ci.yml`
- 29 scenario files:
  - replay-turn-streams, thread-opens-by-link, mobile-opens-a-seeded-thread, sent-message-keeps-leading-spaces, queued-edit-uses-selected-model, steered-compact-waits-for-turn;
  - acp-titled-empty-choice-label, acp-session-list-keeps-full-pages, opencode-background-result-wakes-thread, terminal-large-paste-reaches-program, confirmed-push-keeps-its-branch;
  - thread-search-finds-accented-message, markdown-footnote-in-numbered-item, xlsx-sheet-timeout-keeps-reading-position, linked-pull-request-tab-shows-merged-state, issues-shows-failed-refresh;
  - workflow-step-time-follows-app-language, held-scheduled-occurrence, renamed-fork-keeps-its-name, failed-commit-keeps-excluded-files, cancelled-worktree-setup-removes-its-worktree;
  - handoff-picks-project-on-linked-machine, notebook-shows-visible-saved-output, mobile-usage-cost-follows-app-language, side-chat-retry-does-not-leave-empty-fork, stopped-question-keeps-preparing-image;
  - proposed-plan-title-once-after-code, live-thought-keeps-literal-double-asterisks, codex-login-after-missing-home.

### Partially

- `packages/contracts/src/orchestrationV2.ts` (lines 5387–5431)
- `apps/server/src/provider/ProviderInstanceRegistryHydration.ts` (lines 89–128)
- `apps/server/src/cli/auth.ts`, `thread.ts`, `runningServer.ts`, `config.ts`
- The root and `apps/server` vite configs; the root, `scripts` and `apps/server` `package.json`
- The Claude, Cursor, OpenCode, Pi and Muse adapter testkits (grep hits only)

### Not at all

- The individual `*output.ts` fixture assertions
- `OpenCode2AdapterV2.testkit.ts`; most of `ClaudeAdapterV2.testkit.ts`
- The transcript recorder scripts
- `apps/server/integration/*`
- The OrchestratorReplayRecovery, ThreadFork and ThreadMergeBack tests
- `.github/workflows/windows-tests.yml`
- The remaining 360 scenario files
- `scripts/scenarios/composer-menu.ts`, `image-compression-hold.ts`, `issue-link-picker-fixture.ts`
