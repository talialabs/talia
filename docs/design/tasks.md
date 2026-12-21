# Tasks for the first night

Read [plan.md](plan.md) first. Paths are under `$TALIA_UPSTREAM/apps/server/src/`; `v2/` is `orchestration-v2/`, `O` is `v2/Orchestrator.ts`. Line ranges were checked against the pin (commit `e6cb4d2`). "Notes" are `docs/upstream/<nn>-*.md`; `docs/upstream/drift.md` says what changed since they were written.

**Goal:** the unmodified web app signs in, lists projects and threads, starts a thread, sends a message to the real `claude`, shows the answer with tool calls and permission requests, stops it, and shows the same after a restart.

## How to read this

- **★** is on the shortest path to a real Claude turn, **◆** on the path to seeing it in the web app. Without a mark: finish the goal, or later.
- **Start** says what must be merged first. `now` means the interface crates and `talia-contracts` on this branch are enough, with the fakes of `talia_kernel::testing`. A task that uses `talia-store` can start on its branch (`feat/talia-store-sqlite`); its `Store::write` and `Store::read` are stable enough to code against.
- **Level**: O for Opus (much state, races, or unclear rules), S for Sonnet (large but plain).
- Sizes are Rust lines with tests. Report PARTIAL when the size runs over, and name the rest.
- "Leave out" is agreed. Code that meets a left-out case returns the plain error for it, never a wrong success, and says so in the as-built note.

Every proof has two parts. The crate's own tests compare with answers from upstream's code run under Node (script and answers committed). The coordinator's `parity/` run compares whole servers later. For decisions the cheap way is the same everywhere: run upstream's orchestrator on a database, dispatch the command, dump the new event and effect rows, and let the Rust test load the same rows into `FakeReads` and compare the `Plan`. **T07 builds that script first** (`tools/upstream-decide/`) and commits it within its first half hour; the other command tasks reuse it.

## Order

```
wave 1 (now)      T01–T19
wave 2            T21 assemble ★, T22 assemble with the web app ◆; T20, T23, T24 feed them
wave 3            T25–T31: worktrees, delegation, the rest of daily use (many can start now)
```

Shortest path to a real turn, without the web app: T01, T02, T03, T04, T05, T06, T07, T08, T09, T10, T20, then **T21** sends `thread.create` and `message.dispatch` over `/ws` and sees the answer in the event log. Everything else in wave 1 runs beside it.

## Wave 1: start now

### T01 ★ `talia-fold`: events into tables and records
- **From** `v2/ProjectionStore.ts` in-memory fold 1291-1700, SQL apply 3128-4246; `v2/TurnItemPositionStore.ts` 1-140. Notes 16.
- **Expose** `apply(tx: &WriteTx, events: &[StoredEvent]) -> Result<(), FoldError>`, `place(tx, events)` for turn-item positions, and `MemoryOverlay` implementing the kernel's `Overlay`. Commit these signatures first: T02 calls them.
- **Leave out** the prepared-statement batch for progress (`prepareProgress`), search index rows, retained windows (`ProjectionStore.ts` 4247-5013).
- **Proof** Node applies a list of events (one per type, plus late and repeated updates) to a database and to a projection object; compare every table row byte for byte, and the records. Start **now**. Size 3,000. **O**

### T02 ★ `talia-log`: event log, receipts, effect rows, publishing
- **From** `v2/EventSink.ts` 95-1520; `persistence/OrchestrationEventStore.ts` 415-940; `v2/CommandReceiptStore.ts`; `persistence/OrchestrationCommandReceipts.ts`; `v2/EffectOutbox.ts` 330-1052. Notes 10.
- **Expose** `EventSink` and `Outbox`.
- **Leave out** provider batches (`EventSink.ts` 1529+, `ProviderCommitBatch.ts`), project commands until T14 asks, pruning.
- **Proof** the same commits through upstream's sink and this one give the same rows in `orchestration_v2_*`; tests for each guard, for a repeated command id, for a subscriber that joins during a write. Start **now** with a closure in place of T01. Size 3,000. **O**

### T03 ★ `talia-engine`: dispatch pipeline, effect workers, reactors
- **From** O 18617-18660 (router entry), 19306-19872 (replay, receipt, locks); `v2/EffectWorker.ts` 843-1283; `ws.ts` 3158-3258 (`dispatchCommand` and its error mapping). Notes 01.
- **Expose** `Dispatcher`, the `dispatchCommand` method, start hooks for the four lanes, the reactor runner.
- **Leave out** analytics, launch slots, delete/archive cascades over a tree (single thread only; T27 adds them).
- **Proof** with `FakeSink` and handlers in the test: a replayed id, a stored refusal, a refusal that is not stored, two commands on one thread in order, two threads at once, lane isolation, retry delays (injected clock). Retry and refusal texts against Node. Start **now**. Size 2,500. **O**

### T04 ★ `talia-reads`: `Reads`
- **From** `v2/ProjectionStore.ts` 5089-5372 (recent runs), 5373-6976 (`readCanonicalProjection`), 7234-7626 (recovery), 7651-7943 (turn start), 8586-9602 (control reads). Notes 16, 17.
- **Leave out** filters no wave 1 task uses: return `ReadError` for them. Order of work: no filter, then `run_ids`, `run_statuses`, `include_latest_run`, `turn_item_*`, `recent_command_runs`.
- **Proof** a database made by upstream (`verifier/` recordings replayed, or T07's script); Node prints `getThreadRecords` for a list of calls; compare JSON. Start **now** (schema: `docs/upstream/schema-head-173.sql`). Size 3,000. **O**

### T05 ★ `talia-rules`: shared pure helpers
- **From** O 717-782 and 867-1940; `v2/contextBoundary.ts`, `v2/QueuedRunOrder.ts`, `v2/modelSwitch.ts`, `v2/IdleCompaction.ts`, `v2/NotificationMailbox.ts`, `v2/runInterruptResult.ts`, `v2/UserFacingErrors.ts`, `v2/CommandPolicy.ts`; the helpers these import from `packages/shared/src/`.
- **Order** first `nextRunOrdinal`, run and session predicates, title helpers, `CommandPolicy` (T06 and T07 want them in the first hour; commit in small steps).
- **Leave out** guest share, linked environments, voice.
- **Proof** a table of inputs and Node's outputs per function. Start **now**. Size 3,000. **S**

### T06 ★ `talia-cmd-thread`: thread commands
- **From** O 4880-5068 (create, visit), 5293-7057 (`dispatchThreadMutation`; the cases are at 6052-6750), 12856-12959 (created-thread record). Notes 02, 22.
- **Do first** `thread.create`, `thread.metadata.update`, `thread.model-selection.set`, `thread.runtime-mode.set`, `thread.interaction-mode.set`, `thread.visit`. Then archive, unarchive, settle, unsettle, snooze, unsnooze, pin, unpin, reorder, mark-unread, tags, title regeneration, delete.
- **Leave out** pull request and issue links, guest share 5187-5279, workspace move, groups, tool overrides.
- **Proof** the decide script for each command, on a new thread, a running one and an archived one. Start **now**. Size 3,000. **S**

### T07 ★ `talia-cmd-message`: a message starts a run
- **From** O 8550-9957 (guards, title, modes, queue decision) and 9958-11575, where 11024-11575 writes scope, run, attempt, node, message and item. `v2/ThreadMessageIntake.ts` for the caller's side. Notes 03.
- **Do first** the script `tools/upstream-decide/` (above). Then: idle thread, no fork, no provider switch, start now. Then: a run is active, so queue (O 9431-9957).
- **Leave out** steer O 7675-8516 and restart-with-message (T25), the fork, switch, handoff and merge-back branches in O 9958-11440 (T28), source plans, mailbox deliveries, automatic mode. Each returns a refusal that says so.
- **Proof** decide script: first message, second message, with attachments, with changed model or mode, while a run is active, on an archived and a snoozed thread. Start **now**. Size 3,000. **O**

### T08 ★ `talia-run`: one turn to the end
- **From** `v2/RunExecutionService.ts` 703-2778; `v2/ProviderEventIngestor.ts` 1-541; `v2/assistantStreaming.ts`; `v2/RunFinalizationService.ts`. Notes 05.
- **Expose** `RunExecutor`.
- **Leave out** lifecycle of child threads (`RunExecutionService.ts` 1639-1891) beyond storing what arrives, rewound runs (`ProviderEventIngestor.ts` 541+), preview activity, checkpoint details (ask `wants::<dyn CheckpointScopes>()`).
- **Proof** tapes: feed recorded adapter events through `FakeSession`, compare the stored events with `verifier/expected/claudeAgent`. Text, tool call, approval, failure, interrupt, process death. Start **now**. Size 3,000. **O**

### T09 ★ `talia-sessions`: live sessions
- **From** `v2/ProviderSessionManager.ts` 502-4343, of which first: open and lookup 3704-4343, attach 2278-2578, event pump 3425-3632, busy turns 2908-3306, release 1875-1997 with its writes 1151-1695; `v2/RuntimePolicy.ts`; `v2/ProviderTurnControlService.ts` (interrupt, steer) and `v2/RuntimeRequestService.ts` as effects `provider-turn.interrupt`, `provider-turn.steer`, `runtime-request.respond`, `provider-session.detach`. Notes 05.
- **Leave out** MCP credentials, prompt suggestions, idle release (T26), unload of single threads (all in `ProviderSessionManager.ts`: 845, 1998-2277, 2579-2817).
- **Proof** `FakeSession`: two threads on one session, close while a turn runs, death of the process, respond after the session went away. Written events against Node with upstream's own fake adapter. Start **now**. Size 3,000. **O**

### T10 ★ `talia-claude-events` and `talia-claude`: the Claude adapter
Two crates, two builders. Notes 07, 08, 20.
- **T10a `talia-claude-events`** (**O**, 3,000): from `v2/Adapters/ClaudeAdapter.ts` 5579-5971 (failures, artifacts, turn context), 7677-7900 (context usage), 8596-8787 and 10158-10560 (tool calls), 9550-9955 (subagents), 10015-10157 (plans), 10857-11290 (reasoning, text), 11291-11743 (end of turn), 12646-14539 (one handler per message type). A struct with `fn message(&mut self, m: &Message, now) -> Vec<AdapterEvent>`, no I/O. **Leave out** workflows 8993-9378, wakes 11936-12142 (T26), task roster 12440-12645, transcript files. **Proof** `verifier/tapes/claudeAgent` in, `verifier/expected/claudeAgent` out. Agree the struct's name and method with T10b in the first commit.
- **T10b `talia-claude`** (**O**, 3,000): 1778-2356 (spawn), 2691-2946 (options), 3760-3951 (user message), 10708-10825 and 14798-15063 (`canUseTool`), 15232-15552 (questions), 15831-16177 (open), 16178-16842 (start, interrupt), 16843-17028 (steer), 17705-18106 (resume), 18417-18472; `provider/Drivers/ClaudeDriver.ts`. **Leave out** elicitation 15067, hooks for MCP, compaction 17285, rollback, fork. **Proof** the scripted fake of `talia-claude-cli`: the lines and command line sent equal upstream's (note 20), an approval round trip, interrupt during a tool.
- Start: **now**; T10b on branch `feat/talia-claude-cli-crate`.

### T11 ◆★ `talia-server`: the binary
- **From** `server.ts` 994-1114 (routes), `config.ts`, `cli/`, `serverRuntimeStartup.ts` 552-650, `ws.ts` 5057-5198 (`/ws`), `serverOwnership.ts`. Notes 11, 14.
- **Do** options with upstream's names (`--port`, `--base-dir`, `--no-browser`, …), state folder, owner lock, open the store, provide `Store`, `ServerOptions`, `Env`; the feature list; copy `RpcTable` into `talia-rpc`; phases with commands refused until Recover is done; clean stop on SIGTERM. The auth check is a service from T12; until then a test session behind a flag that only tests set.
- **Leave out** service installation, updates, desktop, tracing upload.
- **Proof** a real socket: an unbuilt one-shot method, an open silent stream, an unknown tag, compared with upstream's frames; start, stop, start again on the same folder; second instance refused. Start on branch `feat/talia-rpc-server`. Size 1,500. **S**

### T12 ◆ `talia-auth`
- **From** `auth/EnvironmentAuth.ts` (browser session 1032, request check 1648), `auth/SessionStore.ts` (issue 731, verify 830, socket ticket 1114), `auth/PairingGrantStore.ts` (issue 458, consume 533), `auth/http.ts` 293-635, `auth/RpcAuthorization.ts`, `auth/utils.ts`, `auth/EnvironmentAuthPolicy.ts`, `auth/ServerSecretStore.ts` (signing key); `startupAccess.ts` (the pairing address printed at start); `ws.ts` 2910-2991. Notes 11.
- **Expose** `trait SessionCheck { async fn authenticate(&self, parts: &http::request::Parts) -> Result<ClientSession, Response> }` in this crate for T11, which registers it.
- **Leave out** MCP OAuth, DPoP, cloud accounts, OAuth token exchange unless the web app calls it.
- **Proof** the same requests to both servers with a fixed key and clock: status, body, cookie attributes. Sessions that upstream wrote are accepted. Start **now**. Size 3,000. **O**

### T13 ◆ `talia-settings`
- **From** `serverSettings.ts` 1-1881, `keybindings.ts` 1-870, `settingsSecrets.ts`; `ws.ts` 2451-2494 (six methods). Notes 12 §1(c).
- **Leave out** managed policy, secret providers other than the local file, MCP server secrets.
- **Proof** settings files (empty, full, invalid, unknown keys) read and written by both; the redacted form for a client. Files are replaced atomically. Start **now**; decoding errors need `talia-schema`. Size 3,000. **S**

### T14 ◆ `talia-projects`
- **From** `v2/ProjectStore.ts`, `v2/ProjectCommands.ts`, `project/ProjectService.ts` 1-1073, `project/ProjectMutation.ts`; `ws.ts` 4686-4760 (`projectsMutate`); bootstrap project `serverRuntimeStartup.ts` 302-386.
- **Expose** `ProjectFolders`, the project part of the shell for T16.
- **Leave out** cloning, favicon, enrichment, managed folders, session import.
- **Proof** create, rename, reorder, delete against Node: rows, answers, errors for a missing folder. Start **now**. Size 2,500. **S**

### T15 ◆ `talia-config`, `talia-web`, `talia-placeholders`
One builder, three small crates.
- **From** `ws.ts` 2247-2840 (config stream), 2841-2909 (probe, lifecycle), 360-968 (compact forms); `environment/ServerEnvironment.ts` and `ServerEnvironmentLabel.ts` (descriptor, `/.well-known/t3/environment`); `serverLifecycleEvents.ts`; `http.ts` 276-466 and 842-923 (assets), 924-981 (upload), 982-1251 (static files). Notes 12 §1(c), §1(d) for the placeholders.
- **Leave out** editor and endpoint discovery (empty lists), themes, usage limits, host pressure. Advertise a capability only when it is built.
- **Proof** the first config item of both servers with the same settings, compared key by key with a list of allowed differences; headers and `ETag` of static files. Start **now**. Size 3,000. **S**

### T16 ◆ `talia-shell`: the thread list
- **From** `v2/ProjectionStore.ts` 2471-2891 (one row), 12384-12782 (SQL), 13464-13595 (decode), 13823-13979 (listings); `v2/ShellStream.ts`; `ws.ts` 1775-2136, 3716-3769; `v2/http.ts` 170-395 (the shell route); compact form `packages/contracts/src/orchestrationV2ShellWire.ts`. Notes 17.
- **Leave out** `resumeFrom` by change log (send a snapshot instead), awareness, pull request snapshots.
- **Proof** a database with threads in each state: Node's `getShellSnapshot` equals ours; then the stream's items for a sequence of events. Start **now**. Size 3,000. **O**

### T17 ◆ `talia-timeline` and `talia-thread-stream`: one thread
- **From** `v2/ProjectionStore.ts` 9939-12186; `v2/threadHistoryPaging.ts`; `v2/threadSnapshotBody.ts`; then `v2/ThreadStream.ts`, `v2/WireProjection.ts`, `v2/LiveStreamBudget.ts`; `ws.ts` 1505-1774 and 3029-3138.
- **Do first** the snapshot window and `subscribeThread` (snapshot, `synchronized`, live events): a thread must open. Then history pages.
- **Leave out** search, deferred work modes, transcript export, detached pages. Commit order: timeline, then stream. Hand the stream crate to a second builder if the first passes 3,000 lines.
- **Proof** Node's window and pages for the recorded threads, JSON equal; stream items while events are appended, including a subscriber that reconnects with a sequence. Start **now**. Size 4,500 in two crates. **O**

### T18 ◆ `talia-providers`
- **From** `provider/ProviderRegistry.ts`, `v2/ProviderAdapterRegistry.ts`; `provider/ClaudeProvider.ts` 550-1070 (probe, status, pending); `provider/ClaudeModelCatalog.ts`, `ClaudeModelManifest.ts`; `ws.ts` 2494-2616 (refresh).
- **Expose** `AdapterCatalog` from `DriverList`, the `providers` config part.
- **Leave out** every driver but Claude (list them as disabled), installation, sign-in, usage limits, per-folder catalogs.
- **Proof** probe results for a scripted `claude --version` and `initialize` answer: installed, missing, too old, signed out. Start **now**; probing through `talia-claude-cli`. Size 2,500. **S**

### T19 `talia-cmd-control`: Stop and answers
- **From** O 16265-16748 (interrupt), 16957-17092 (stop thread), 15667-15726, 15949-16145 (unresponsive, background work), 13506-14036 (answer a request, delivery failed), 14037-14077 (dismiss). Notes 04.
- **Do first** `run.interrupt` and `runtime-request.respond`: both are needed for the goal.
- **Leave out** delegated children (call `DelegationHooks` when present), subagent stop 16146-16264, rollback.
- **Proof** decide script: interrupt a starting run, a running one, one waiting for an answer, a finished one; every kind of answer. Start **now**. Size 3,000. **O**

## Wave 2: put it together

### T20 ★ `talia-turn-start`
- **From** `v2/ProviderTurnStartService.ts` 440-775 (controls, first writes), 957-3640 (start; read 1192-1517 failure, 2426-3283 load the native thread, 3284-3455 start), 3456-3640 (lost session). Notes 06.
- **Expose** `TurnStarter`, effects `provider-turn.start` and `provider-turn.restart`.
- **Leave out** handoffs 2026-2420, prepared compaction 776-956, shared checkouts 3641-3851 (all in the same file), voice and mailbox prompts.
- **Proof** `FakeReads` and `FakeSession` with the run T07 plans: the session call sequence and written events against Node. New thread, second turn, turn after restart (resume), failed open with and without retry. Start **now** against the fakes; needs T07 and T08 to finish. Size 3,000. **O**

### T21 ★ First real turn
- **Do** connect T01–T11 and T20 in `talia-server`; a test that talks to `/ws`: create a project row and a thread, dispatch a message, wait for the run to end; once with the scripted `claude`, once by hand with the real one in a temporary folder. Fix what does not fit, in the owning crate.
- **Start** when T01–T09, T10a, T10b, T11, T20 are merged. T12 is not needed (test session). Size 800. **O**

### T22 ◆ The web app
- **Do** connect T12–T19, T23 and T24; open the pinned web app on a talia server with a temporary home; go through the goal step by step, then restart and look again. List every console error and failed method; fix or file each. Then point `parity/` at it.
- **Start** when T21 and those are merged. Size 1,000. **O**

### T23 `talia-launch`, local folder ◆
- **From** `v2/ThreadLaunchService.ts` 112-497, 1567-1918; `ws.ts` 3770-3934; `v2/ThreadMessageIntake.ts`; attachments `v2/AttachmentClaims.ts`.
- **Do** `launchThread` for a thread in the project's folder (the web app's "new thread"): thread, first message, generated title off. Refuse the worktree strategy until T29.
- **Proof** answer and events against Node for: new thread, repeated command id, reused thread, disabled provider. Start **now** against a fake `Dispatcher`; must be merged for T22. Size 1,500. **S**

### T24 ◆ `talia-recovery`: after a restart
- **From** `v2/ProviderRuntimeRecoveryService.ts` 259-1316; `v2/RestartContinuation.ts`; O 3941-4034. Notes 05.
- **Do** in phase Recover: end runs, turns, requests and tools the last process left open; cancel effects of dead processes; on stop, `prepareForShutdown`. Without this the third part of the goal (restart) shows a thread that runs forever.
- **Leave out** continuing a run after the restart; it ends as interrupted.
- **Proof** databases copied from upstream in the middle of a turn, at a permission request and with a queue; compare the events recovery writes. Start **now** with fakes. Size 2,000. **O**

## Wave 3: daily use, worktrees, delegation

### T25 `talia-cmd-queue`: queue and steer
- **From** O 2670-3933 (cancellations, failed starts, next run), 4229-4425 (unread steers, resume), 7608-8516 (steer), 14078-14775 (promote, reorder, cancel, edit), 20033-20277 (run-ended reactor). Notes 02.
- **Do first** `start_next` and the reactor: a queued message must start when the run ends. Start **now** with fakes. Size 3,000, then a second task for steer. **O**

### T26 Claude in the background
- `ClaudeAdapter.ts` 11936-12645 (wakes, task roster), 15553-15830 (hooks), 17285-17633 (compaction), in `talia-claude-events` and `talia-claude`; `v2/ProviderSessionManager.ts` 1998-2277 (idle release). Start after T10 and T21. Size 3,000. **O**

### T27 `talia-checkpoints`
- `v2/CheckpointService.ts`, `v2/CheckpointCaptureService.ts`, `v2/CheckpointRollbackService.ts`; O 17093-17401 (request; register the command here); diffs `ws.ts` 3667-3686. Proof: git refs and changed files equal upstream's for the same folder. Start on branch `feat/build-talia-git-crate`, **now**. Size 3,000. **O** Also in this wave, for the engine's owner: tree locks for archive and delete (O 19778-19872), `v2/ThreadDeletion.ts`.

### T28 `talia-cmd-fork`
- O 7058-7588 (detach, adopt, fork, merge back), 9958-11440 (their branches of a start), `v2/ProviderSwitchService.ts`, `v2/ThreadForkService.ts`, `v2/ContextHandoffService.ts`, and `v2/ProviderTurnStartService.ts` 2026-2420. Start after T07 and T20. Two tasks of 3,000. **O**

### T29 Worktree threads: `talia-launch` and `talia-vcs`
- Launch: `v2/ThreadLaunchService.ts` 498-1413 (base check, background preparation), 1414-1566, 1974-2098; O 14843-15244 (prepared run: progress, release, fail, retry), 4198-4228; `project/WorktreeSetupTracker.ts`, `project/ProjectSetupScriptRunner.ts`. Worktree creation comes from `talia-git`. Start after T23. Size 3,000. **O**
- `talia-vcs`: `ws.ts` 3260-3282 and 4820-4983 (refs, worktrees, pull); `vcs/VcsStatusBroadcaster.ts`, `git/GitWorkflowService.ts`. Start **now** on `talia-git`. Size 2,500. **S**
- **Proof** a launch in a repository with a setup script: folder, branch name, events; a failing script; the base branch missing; retry.

### T30 `talia-cmd-delegation`
- O 2386-2669, 4426-4869 (completion), 11591-12096 (request, follow-up), 12746-12855 (wake policy), 17402-18606 (planning, delivery), 19937-20032 and 20278-20599 (parent sync, recovery); `v2/DelegateLaunches.ts`, `v2/DelegatedTaskQuestionReactor.ts`, `v2/NotificationMailbox.ts`. Notes 03, 04.
- Two builders: (a) request, child thread, completion of one task; (b) groups of tasks, wakes, recovery. Leave out linked environments (O 12275-12745). Start (a) after T07 and T19. Size 3,000 each. **O**

### T31 `talia-mcp` and `talia-threads`
- `mcp/` server and the `delegate_task`, `task_status`, `task_cancel` tools first, then `t3_thread_*`; `v2/ThreadManagementService.ts` 991-1730 (send, wait), 1731-2210 (interrupt, force stop), 2211-2514 (stop delegated tasks); session credentials `v2/ProviderSessionManager.ts` 845 ff. Tool names stay upstream's. Notes 23. Start **now** for the MCP protocol and tool schemas, after T30a for the calls. Two tasks of 3,000. **S** and **O**

## Who can start at once

As soon as this branch is merged, 24 builders: T01, T02, T03, T04, T05, T06, T07, T08, T09, T10a, T12, T13, T14, T15, T16, T17, T19, T20, T23, T24, T25 on this branch alone, and T10b, T11, T18 with one other branch. With fewer builders, take them in this order: T02, T07, T01, T04, T08, T09, T10a, T10b, T20, T03, T06, T11, T05, T12, T17, T16, T19, T15, T14, T13, T23, T24, T18, T25.

## What usually goes wrong

From the first attempt's notes:

- A run that never ends because one path forgot its final events. T08 owns the rule: whoever starts a run ends it, on every path, including a panic.
- The client treats a closed `subscribeServerConfig` as a lost connection. It stays open forever.
- `subscribeShell` and `subscribeThread` must send `synchronized`, or the client reloads after 30 seconds.
- `JSON.stringify` order and number format show up in stored rows. Use `talia-json`, never `serde_json::to_string`, for anything stored or sent.
- Stack depth: deeply nested futures overflowed. `CommandHandler` boxes at each nesting; keep it that way.
