> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 0/3 (0%) of cited lines unchanged, 27% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Upstream T3 Code: study notes for the Rust rewrite

These notes record what was learned by reading the upstream T3 Code server before any Rust was written. They are reference material, not a plan. Each numbered note covers one area and says exactly which upstream lines were read and which were not.

- Source: `pingdotgg/t3code` (MIT) at commit `5c94125ba96bf33835f8d2eddedd13bef4dee550`, the tip of the redesign stack (branch `maria/redesign/6-workspace-panes`).
- `scripts/setup-upstream.sh` checks that commit out on a machine, with its dependencies; `. scripts/upstream-env.sh` then gives `$TALIA_UPSTREAM`. See [AGENTS.md](../../AGENTS.md).
- Read on 2026-12-07 by 16 reading passes (8 first-pass area surveys, 8 second-pass line-by-line reads).
- All paths in the notes are relative to the upstream repository root.

## What talia is

talia is a Rust rewrite of T3 Code. The decisions so far:

| Topic | Decision |
|---|---|
| Why | T3 Code steadily uses 2+ GB of RAM; talia is also meant to become its own product later. |
| Scope | Everything in Rust eventually, including a native UI. |
| First goal | A working replacement of the core app. Changes to behaviour come after that. |
| Order | Rust server first, wire-compatible with upstream, so the upstream web UI can run against it. Native UI after. |
| Verifier | Upstream's own tests: the replay transcripts, and the end-to-end scenarios run on the upstream frontend. |
| Database | The Rust server opens the existing T3 Code database, so existing threads carry over. |
| Platform | macOS only as the place talia runs. The server is developed and tested on Linux as well; upstream's replay tests pass on both. |
| UI toolkit | Undecided. GPUI and Rune (`anomalyco/rune`, pre-release) are to be compared. |
| Baseline | The pinned commit above. Intent: re-pin to the first upstream stable release that contains the redesign. |

## Baseline details

- Upstream `main` was at `9e6c4996` on 2026-12-07. The latest stable release was `v0.1.14` (`c0eed7328`, 2026-12-05).
- The redesign is six stacked open pull requests, #28839 to #28845 (`maria/redesign/1-primitives-shell` to `6-workspace-panes`), based on main `f0a9d8165`.
- The stack already contains `v0.1.14` plus about 420 later main commits, so "stable plus redesign" is not a separate thing that can be built.
- The stack touches `apps/web` (about 1,100 files), `packages/contracts` (17) and `apps/server` (52). It adds no database migrations.
- Upstream rebases these branches often. Read the spec from the pinned commit, not from the branch.

## Size of upstream

| Part | Source lines (approx.) |
|---|---|
| `apps/server` (Node, Effect) | 399,000 |
| `apps/web` (React) | 406,000 |
| `apps/desktop` (Electron shell) | 52,000 |

The server is event-sourced over SQLite: commands produce events, events update projections, and side effects go through an outbox table.

## Where the memory goes

Resident memory of a running T3 Code, measured on 2026-12-07:

| Process | MB |
|---|---|
| Renderer (web UI) | 633 |
| Server (Electron running as Node) | 402 |
| Electron main | 167 |
| GPU and utility processes | 146 |
| Device helpers | 112 |
| **Total** | **about 1,460** |

Each `claude` CLI session adds about 300 MB on top, and those stay under any rewrite. The server's 400 MB is mostly V8 heap (about 386 MB). A Rust server removes that part; the renderer's 633 MB only goes away with the native UI.

## The notes

| Note | Covers | Pass |
|---|---|---|
| [01](01-orchestration-pipeline.md) | Command pipeline, event sink, outbox, effect workers, provider event ingestion | first |
| [02](02-orchestrator-queue-and-thread-commands.md) | `Orchestrator.ts` 2213–7795: queue start, thread commands, steer and restart | second |
| [03](03-orchestrator-message-dispatch.md) | `Orchestrator.ts` 6929–12281: message dispatch, steering, delegation, card handlers | second |
| [04](04-orchestrator-requests-interrupt-rollback.md) | `Orchestrator.ts` 1–1799 and 12085–17229: helpers, runtime requests, prepared runs, interrupt, stop, rollback | second |
| [05](05-sessions-and-run-execution.md) | `ProviderSessionManager.ts`, `RunExecutionService.ts` | second |
| [06](06-turn-start-launch-settlement.md) | Turn start, thread launch, thread management, settlement, message intake | second |
| [07](07-claude-adapter.md) | Claude adapter: SDK surface, lifecycle, event mapping, permissions, fixtures | first |
| [08](08-claude-background-work-and-wakes.md) | Claude adapter 6564–12182: background work, wakes, subagents, steering | second |
| [09](09-codex-acp-provider-framework.md) | Codex and ACP adapters, provider framework | first |
| [10](10-persistence.md) | SQLite schema, encoding, migrations, retention, on-disk layout | first |
| [11](11-wire-protocol-http-auth.md) | WebSocket RPC framing, HTTP routes, auth | first |
| [12](12-client-calls-and-socket-server.md) | What the web client calls; the server side of the socket (`ws.ts`) | second |
| [13](13-git-checkpoints-workspace-terminal.md) | Git, checkpoints, worktrees, workspace files, terminals | first |
| [14](14-boot-mcp-feature-triage-memory.md) | Boot and wiring, MCP, feature triage, memory | first |
| [15](15-test-harnesses-as-verifier.md) | Replay fixtures and end-to-end scenarios as the verifier | first |
| [16](16-projection-store-part-1.md) | `ProjectionStore.ts` 1–6383: SQL and in-memory folds, the thread projection read, shell helpers, recovery queries | second |
| [17](17-projection-store-part-2.md) | `ProjectionStore.ts` 6384–12290: the SQL shell snapshot, context reads for commands, recovery reads, history paging | second |
| [18](18-codex-adapter.md) | Codex adapter: all of `CodexAdapterV2.ts`, `effect-codex-app-server`, checked against the Codex recordings | second |
| [19](19-coverage-of-the-recordings.md) | Line coverage of each replay recording, the plan against it, `TestClock.adjust`, how the answer key's stored events were dumped ([tables](19-coverage-tables.md)) | measured |
| [20](20-claude-cli-wire.md) | How the `claude` CLI is driven: command line and environment, every stream-JSON message and control request in both directions, and what each entry of the Claude recordings is on the wire. Based on the SDK source and on captures of the real CLI in [`verifier/claude-cli/`](../../verifier/claude-cli/README.md) | measured |
| [21](21-acp-adapter.md) | ACP adapter: all of `provider-acp/src/server/adapter.ts`, the registry, fx and kiro flavors, the frames `AcpSessionRuntime` and `effect-acp` send, checked against the 40 ACP recordings | second |
| [22](22-daily-use-commands.md) | The commands and effects daily use sends that the recordings never do: who sends each, where it is decided, events, effects, rejections, command ids. Checked against eight scenarios run through upstream's harness ([`verifier/expected-daily/`](../../verifier/expected-daily/README.md)) | first, measured |
| [23](23-mcp-server.md) | The MCP server: the `/mcp` route and its two protocol versions, how a provider process signs in, how the configuration reaches Claude and Codex, the 100 tools ([catalogue](23-mcp-tool-catalogue.md)), the eight tools daily use calls traced from call to command, state outside the event log, what each tool needs from talia. Checked against upstream's own server and a scripted delegation ([`verifier/expected-mcp/`](../../verifier/expected-mcp/README.md)) | first, measured |
| [24](24-linked-environments.md) | Server-to-server linking, OAuth, storage and try isolation, linked thread reads, MCP forwarding and remote delegation | first |
| [26](26-claude-transcript-files.md) | Claude's transcript files as the Agent SDK reads and writes them: where they are, `getSessionMessages` (the conversation chain), `forkSession`, `getSubagentMessages`, and what upstream takes from each | second |
| [schema-head-133.sql](schema-head-133.sql) | Schema of a live database at migration 133 (DDL only, no rows) | |

Where a first-pass note and a second-pass note disagree, trust the second pass: it read the lines.

## Server build order

Original order, with status at `rust-server` `1efd8e98` (2026-12-10). The [handoff](../design/handoff.md) tracks remaining daily-use work and the Friday verification checklist.

1. **Expected-output dump (done 2026-12-07).** Upstream's replay harness was run over every transcript and the inputs and final state were saved. This is what the Rust server is compared against. See [`verifier/README.md`](../../verifier/README.md) and note 15.
2. **Wire types and framing — built; method coverage partial.** Types are [generated from upstream's contracts](../../crates/talia-contracts/README.md); the [RPC interop checks](../../crates/talia-rpc/tests/it/interop.rs) exercise framing. The [method table](../../tools/rpc-status/status.tsv) has 209 handlers, 60 failing placeholders and six silent streams. A handler can still have unbuilt branches.
3. **Orchestration core — built for the recorded main paths.** SQLite event store, dispatch, projections, outbox and the Codex adapter are in place (see [core milestones](../design/core.md#14-milestone-plan)). The [committed tape baseline](../../crates/talia-conformance/tests/passing.txt) expects 138/158, including 28/28 Codex; the [audit](../../crates/talia-conformance/AUDIT.md) accounts for the other 20. Delegation, settlement, PR sync, GitHub issues, workflow scripts and peer linking have shipped since the original exclusions, with limits in [core D16](../design/core.md#1-decisions). The [MCP tool list](../../crates/talia-mcp/built-tools.txt) contains 64 of 100 catalogue tools.
4. **Claude — built, parity partial.** The adapter drives the `claude` CLI directly; [as-built notes](../design/as-built/talia-claude.md) cover the probe, elicitations, transcript and host-scope gaps. The browser smoke covers Claude turns, steering, Stop, worktree delegation and synthetic sign-in; this is not a real-account pass.
5. **ACP agents — built, parity partial.** The generic adapter serves the registry, fx and kiro paths (40 recordings in the tape baseline). Antigravity is not in that answer key; [its as-built notes](../design/as-built/talia-acp.md) list separate Node/mock checks and remaining gaps. See notes 09 and 21 for the upstream spec.
6. **Upstream web UI on the Rust server — smoke works, full suite unconfirmed.** The [December 10 browser run](../design/as-built/try-it-results.md) passed 34/37 steps against stubs. The Issues page gate blocked three steps despite successful direct issue RPCs. No run count for the 389 upstream scenarios is established here (notes 12 and 15).
7. **Daily use — not cut over.** The [cutover guide](../design/cutover.md) records synthetic checks, not a rehearsal on an isolated copy of the real state. Do that rehearsal before switching; no real-state memory comparison is confirmed here.

The GPUI versus Rune comparison can run alongside any of these.

## Findings that shape the design

- **Compare final projections, not event logs.** Stored events depend on timing: text snapshots are throttled (400 ms, with an 800 ms idle flush), events are batched (up to 64 events or 1 MB), superseded snapshots are dropped, and event ids are random UUIDs. Two correct runs produce different logs. (Note 01.)
- **Command handling is not pure.** Decision code probes live sessions, stats files, reads adapter capabilities and prepares checkpoint scopes. About 38 write sites skip the command path and write events directly behind guards such as `writeIfRunCurrent`. A design that assumes "decide is a pure function of state" will not match. (Notes 01 to 06.)
- **The projection fold exists twice upstream**, once in memory and once in SQL. The Rust server should have one, and it must behave as the SQL one does: the wire projection, the sidebar shell and the verifier's answer key all come from the SQL side. The two folds differ in at least 13 ways and the two shell derivations in 9. Shell item counts come from SQLite triggers, and many queries force upstream's index names. (Notes 01, 16 and 17.)
- **The final projections in the answer key are the fold of its stored events.** Each record equals the payload of the last stored event for its id, with three small exceptions (note 15, section 4.2). The fold and the projection reads can therefore be built and checked against all 158 files before any orchestrator or adapter exists. The design of the core is in [docs/design/core.md](../design/core.md).
- **`makeOrchestrator` is one closure of about 17,000 lines.** It was read in three ranges (notes 02 to 04). Delegation could be left out of the first slice but now ships ([MCP milestones](../design/mcp.md#3-milestones)); model and provider switching are tied into message dispatch.
- **The Claude adapter is the largest single risk.** It is 17,167 lines, and most of the difficulty is background work and wake handling, not the basic turn. Upstream talks to the CLI through the JavaScript SDK. The messages between the SDK and the CLI are now known from the SDK source and from captures of the real CLI (note 20), so talking to the CLI directly is a matter of following that note. The fixtures are recorded at the SDK call level, so the Rust adapter should expose the same seam and replay them untranslated; note 20, section 7, says what each recorded entry is on the wire. (Notes 07, 08 and 20.)
- **Most of the 275 RPC methods are not needed at first.** Note 12 lists the ones the web client needs to boot and hold a conversation, the ones that must answer with something empty, and the ones that may fail. Leaving capability flags unset switches features off in the client.
- **All git goes through the `git` CLI** with a hardened environment. Keep that; do not use a git library. Checkpoints are hidden refs written through a temporary index and a quarantined object directory. (Note 13.)
- **The live database is large and specific.** Several GB with much free space, write-ahead log, a trigram full-text index. The Rust server should accept exactly migrations 1 to 133, use upserts and not `INSERT OR REPLACE`, and never delete `server-owner.sqlite`. (Note 10.)

## Not yet read

This is the unread list from the December 7 study, not a list of unimplemented features. Later reads include [Antigravity helpers](../design/as-built/talia-acp.md), [pull request sync](../design/as-built/talia-core-pull-request-sync.md) and [project and source-control paths](../design/as-built/talia-server.md). Complete coverage of the original list was not re-audited:

- the ACP helpers the adapter calls but note 21 did not read: `clientPolicy.ts`, `elicitationForm.ts`, `mcpOverAcpBridge.ts`, `clientTerminals.ts`, the process-tree and session-load internals of `AcpSessionRuntime.ts`, and `AntigravityAdapterV2.ts`
- `packages/provider-core`'s `orchestrationInstructions` and `runtimeInstructions`, which write the prompt text every ACP and Codex turn carries
- the larger half of `GitVcsDriverCore.ts`
- `project/`, `pullRequest/` and `sourceControl/` in the server
- the web component trees and the thread client reducer

## Open risks

1. **Claude CLI control messages: mostly closed.** Note 20 read the SDK source (it is in the upstream checkout after all) and captured 18 scenarios from the real CLI, version 2.1.337.
   - Confirmed: the command line and environment for every option upstream sets; `initialize`; 18 of the 19 control requests upstream sends (all but `mcp_oauth_callback_url`; three MCP ones only with error replies) and four of the five the CLI sends (`can_use_tool`, `hook_callback`, `mcp_message`, `elicitation`); the frame order of a turn; interrupt, steering, queued prompts, resume, trimmed resume, a missing session, compaction, background shells, Monitor, subagents, and turns the CLI starts by itself.
   - Still open: frames that could not be forced (`api_retry` and other API-error turns, `commands_changed`, the `request_user_dialog` exchange, `control_cancel_request`, successful MCP OAuth and resource reads); how long the CLI waits for an answer to its own requests; `auto` mode; Windows. The shapes of the first two are in the recordings.
   - New risk in its place: the CLI is whatever version the user has installed, and it changes faster than the SDK. The recordings span 2.1.111 to 2.1.326 and the captures are 2.1.337; frames gain fields and new frame kinds appear between versions. The Rust types must accept unknown fields and unknown frame kinds.
   - Not covered by note 20: session transcript files. [Note 26](26-claude-transcript-files.md) now studies them; [Claude's as-built notes](../design/as-built/talia-claude.md#transcript-reads-the-gaps-round-3-left) mark the remaining gaps.
2. **Effect version gap: closed.** The vendored Effect source that was read is 4.1.6; the runtime is 4.2.0. The RPC envelope and request ids are the same in both, checked in the installed sources and against a live socket running upstream's code (note 11, "Checked against the running code").
3. **Scenario launch chain.** The original full suite starts the server through `start-app.ts`, then `dev-runner.ts`, then `vp run --filter=t3 dev`, then `node src/bin.ts`. Its alternate-server switch and the TypeScript CLI's direct DB writes (81 scenarios) are not confirmed here. The separate [smoke harness](../../tools/try-it/README.md) launches talia directly with an upstream web build and isolated state.
4. **Scenario pass rate.** The original 35–45% estimate for a core-only server was not a measurement. The smoke's 34/37 is a separate suite, not a result for the 389 upstream scenarios.
5. **Dump script: done.** Step 1 has been run; the answer key is in [`verifier/`](../../verifier/README.md). Upstream's final state turned out to be reproducible across runs except for a short list of fields.
6. **Plain thread stream: closed; bounded reads shipped.** Upstream's client accepts a whole-thread snapshot and plain shell. By 2026-12-10 the bounded HTTP snapshot, history paging and bounded socket snapshot also ship (`ad76064c`; [history browser check](../../crates/talia-server/tests/upstream/browser-history.mjs)). Compact shell rows and thread text deltas remain gaps ([try-it §6.1](../design/try-it.md#61-needed-to-see-threads-and-open-one)).
