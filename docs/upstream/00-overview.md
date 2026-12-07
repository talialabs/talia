# Upstream T3 Code: study notes for the Rust rewrite

These notes record what was learned by reading the upstream T3 Code server before any Rust was written. They are reference material, not a plan. Each numbered note covers one area and says exactly which upstream lines were read and which were not.

- Source: `pingdotgg/t3code` (MIT) at commit `5c94125ba96bf33835f8d2eddedd13bef4dee550`, the tip of the redesign stack (branch `maria/redesign/6-workspace-panes`).
- The same commit is stored in this repository as the local tag `spec/t3code-redesign-5c94125`.
- Read on 2026-12-07 by 15 reading passes (8 first-pass area surveys, 7 second-pass line-by-line reads).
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
| Platform | macOS only. |
| UI toolkit | Undecided. GPUI and Rune (`anomalyco/rune`, pre-release) are to be compared. |
| Baseline | The pinned commit above. Intent: re-pin to the first upstream stable release that contains the redesign. |

## Baseline details

- Upstream `main` was at `9e6c4996` on 2026-12-07. The latest stable release was `v0.1.14` (`c0eed7328`, 2026-12-05).
- The redesign is six stacked open pull requests, #28839 to #28845 (`maria/redesign/1-primitives-shell` to `6-workspace-panes`), based on main `f0a9d8165`.
- The stack already contains `v0.1.14` plus about 420 later main commits, so "stable plus redesign" is not a separate thing that can be built.
- The stack touches `apps/web` (about 1,100 files), `packages/contracts` (17) and `apps/server` (52). It adds no database migrations.
- Upstream rebases these branches often. Read the spec from the tag, not from the branch.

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
| [schema-head-133.sql](schema-head-133.sql) | Schema of a live database at migration 133 (DDL only, no rows) | |

Where a first-pass note and a second-pass note disagree, trust the second pass: it read the lines.

## Server build order

1. **Expected-output dump (done 2026-12-07).** Upstream's replay harness was run over every transcript and the inputs and final state were saved. This is what the Rust server is compared against. See [`verifier/README.md`](../../verifier/README.md) and note 15.
2. **Wire types and framing.** Generate Rust types from `packages/contracts`, and implement the WebSocket RPC envelope. See notes 11 and 12.
3. **Orchestration core.** SQLite event store, orchestrator, projections, outbox. Make the Codex recordings pass first: their fixtures are raw wire and the adapter is the simplest. See notes 01 to 06, 09 and 10.
4. **Claude.** Drive the `claude` CLI directly and pass the 42 Claude recordings. See notes 07 and 08.
5. **ACP agents.** About 40 recordings. Also needed for the end-to-end scenarios, because the replay agent they use speaks ACP. See note 09.
6. **Upstream web UI on the Rust server.** Run the 389 scenarios and track the pass count. See notes 12 and 15.
7. **Daily use.** Open the real database and measure memory.

The GPUI versus Rune comparison can run alongside any of these.

## Findings that shape the design

- **Compare final projections, not event logs.** Stored events depend on timing: text snapshots are throttled (400 ms, with an 800 ms idle flush), events are batched (up to 64 events or 1 MB), superseded snapshots are dropped, and event ids are random UUIDs. Two correct runs produce different logs. (Note 01.)
- **Command handling is not pure.** Decision code probes live sessions, stats files, reads adapter capabilities and prepares checkpoint scopes. About 38 write sites skip the command path and write events directly behind guards such as `writeIfRunCurrent`. A design that assumes "decide is a pure function of state" will not match. (Notes 01 to 06.)
- **The projection fold exists twice upstream**, once in memory and once in SQL. The Rust server should have one. (Note 01.)
- **`makeOrchestrator` is one closure of about 17,000 lines.** It was read in three ranges (notes 02 to 04). Delegation is mostly behind optional fields and can be left out cleanly. Model and provider switching cannot: it is tied into message dispatch.
- **The Claude adapter is the largest single risk.** It is 17,167 lines, and most of the difficulty is background work and wake handling, not the basic turn. Upstream talks to the CLI through the JavaScript SDK; only 5 control message subtypes were confirmed from code, the rest are inferred and need a capture from a real CLI. The fixtures are recorded at the SDK call level, so the Rust adapter should expose the same seam and replay them untranslated. (Notes 07 and 08.)
- **Most of the 275 RPC methods are not needed at first.** Note 12 lists the ones the web client needs to boot and hold a conversation, the ones that must answer with something empty, and the ones that may fail. Leaving capability flags unset switches features off in the client.
- **All git goes through the `git` CLI** with a hardened environment. Keep that; do not use a git library. Checkpoints are hidden refs written through a temporary index and a quarantined object directory. (Note 13.)
- **The live database is large and specific.** 6.2 GB with about 1.5 GB of free pages, write-ahead log, a trigram full-text index. The Rust server should accept exactly migrations 1 to 133, use upserts and not `INSERT OR REPLACE`, and never delete `server-owner.sqlite`. (Note 10.)

## Not yet read

Read these when the matching part is built:

- most of `apps/server/src/orchestration-v2/ProjectionStore.ts` (about 12,000 lines)
- about two thirds of `CodexAdapterV2.ts`
- most of `packages/provider-acp/src/server/adapter.ts`
- the larger half of `GitVcsDriverCore.ts`
- `project/`, `pullRequest/` and `sourceControl/` in the server
- the web component trees and the thread client reducer

## Open risks

1. **Claude CLI control messages.** Names for most are inferred. Capture a real session before building note 07's design.
2. **Effect version gap.** The vendored Effect source that was read is 4.1.6; the runtime is 4.2.0. Check the RPC envelope against a live socket.
3. **Scenario launch chain.** The scenarios start the server through `start-app.ts`, then `dev-runner.ts`, then `vp run --filter=t3 dev`, then `node src/bin.ts`. This needs a switch to start a different server binary. 81 scenarios also call the TypeScript CLI, which writes the database directly, so the Rust server must tolerate that.
4. **Scenario pass rate.** The estimate for a core-only server is 35 to 45 percent. Upstream does not run the scenarios in its own CI, so some may already fail there. Measure upstream's own pass count first.
5. **Dump script: done.** Step 1 has been run; the answer key is in [`verifier/`](../../verifier/README.md). Upstream's final state turned out to be reproducible across runs except for a short list of fields.
6. **Plain thread stream.** Whether the web client accepts the uncompressed form of the thread stream was inferred from the decoder, not tested.
