# Plan: how the server is divided

Upstream references are to the pin in `scripts/upstream-pin.sh`; paths are under `apps/server/src/`, and `O` is `orchestration-v2/Orchestrator.ts`. The work itself is in [tasks.md](tasks.md).

## The idea

Upstream's orchestrator is one closure of 19,000 lines (`makeOrchestrator`, O:1941-20961). Its parts share four things: the events and effects a command has collected so far, the thread lock, the reads, and each other. `talia-kernel` turns those four into types, and then every part is a separate crate:

- A **decision** (one `dispatch*` closure) is a `CommandHandler`. It gets a `Decide` context with the held lock, the reads and a growing `Plan`, and it writes nothing. Handlers are found by command type in a table, so a command is built by registering it, in any crate.
- A decision that needs another decision calls `cx.nested(&command)`. A part that needs another part's service asks for a trait of `talia-kernel::ports`.
- An **effect** is what runs after the commit, found by effect type in a second table. A **reactor** follows committed events.

So the message crate, the queue crate and the interrupt crate can be written at the same time against fakes, and none of them imports another.

## Rules

1. One crate, one owner at a time. A crate depends on interface and base crates, never on another feature crate. The exceptions are in the table ("uses").
2. No crate over 15,000 lines. One that passes 10,000 is split before more is added.
3. Interface crates (`talia-app`, `talia-model`, `talia-kernel`, `talia-provider`) change only by addition: a new trait method gets a default body, a new struct field a default. Whoever needs it adds it and names it in the report. The compiler shows both sides.
4. A feature reaches the server through its `Feature`. If a task seems to need a change in `talia-server`, the interface is missing something: add it to `talia-app`.

## How a feature plugs in

```rust
pub struct CmdThread;

impl Feature for CmdThread {
    fn name(&self) -> &'static str { "cmd-thread" }
    fn register(&self, app: &mut Registry) {
        let settings = app.needs::<dyn SettingsReader>();
        let delegation = app.wants::<dyn DelegationHooks>();   // may not be built yet
        app.command("thread.archive", Arc::new(Archive { settings, delegation }));
        app.unary("orchestration.getThreadTitles", titles);
        app.on_start(Phase::Background, sweep);
    }
}
```

`talia-server` holds the list: `const FEATURES: &[&dyn Feature] = &[&CmdThread, …]`. One line per crate, one dependency line in its `Cargo.toml`; the coordinator adds both when merging. `Registry::finish` reports every missing service and every method, route or command claimed twice, all at once, and a test in `talia-server` runs it.

| A feature offers | with |
|---|---|
| A service for others | `provides::<dyn X>(arc)`; taken by `needs` (server does not start without it) or `wants` (optional) |
| RPC methods, HTTP routes | `unary`, `stream`, `http`, `http_fallback` |
| Commands, effects, reactors | `command`, `effect`, `reactor` (from `talia_kernel::OrchestrationRegistry`) |
| A part of the server config | `slot::<ConfigParts>()` |
| An agent driver | `slot::<DriverList>()` |
| Startup and shutdown work | `on_start(phase, …)`, `on_stop(…)` |

The phases are upstream's order (`serverRuntimeStartup.ts:552-650`): Configure, Recover, RecoverDelegatedTasks, StartWorkers, Welcome, Background.

### Methods nobody has built

`RpcTable` answers in this order: a handler; a placeholder; for a known one-shot method a `Die` "… is not available on this server yet", which the client shows as a failed action; for a known stream, nothing, held open. A stream must not `Die`: the client then stops or retries it for the whole session. An unknown name gets upstream's `Unknown request tag: …`. `talia-placeholders` lists the answers the app needs at boot (an empty list, a first item). Building the real method replaces the placeholder without editing it.

An unbuilt command is refused with the same sentence through the normal rejection path. An unbuilt effect type fails that effect at once, with the type in the log.

## Crates

"Uses" names dependencies besides the four interface crates, `talia-contracts`, `talia-json` and `talia-prims`. Sizes are estimates of Rust lines including tests.

### Interfaces (exist, compile, tested)

| Crate | Exposes |
|---|---|
| `talia-app` | `Feature`, `Registry`, `Need`/`Want`, `App`, `RpcTable`, `Unary`, `Streaming`, `RpcRequest`, `RpcError`, `Phase`, `ConfigPart`, `ServerOptions` |
| `talia-model` | Short names for the contract records, `Event`/`EventDraft`/`EventBody` (50 types), `StoredEvent`, `Command`, `ThreadRecords`, `derive::*` ids |
| `talia-provider` | `ProviderAdapter`, `SessionRuntime`, `AdapterEvent`, `AdapterError`, `AdapterCatalog`, all inputs |
| `talia-kernel` | `CommandHandler`, `Decide`, `Plan`, `EffectRequest`, `EffectHandler`, `EventSink`, `Write`/`Guard`, `Outbox`, `Reads`, `RecordFilter`, `Reactor`, `KeyedLocks`, `ThreadGuard`, `DispatchError`, the ports; `testing` with fakes |

### Base (other builders, in progress)

`talia-json`, `talia-prims`, `talia-schema`, `talia-contracts`, `talia-contracts-rpc`, `talia-rpc`, `talia-store`, `talia-git`, `talia-claude-cli`, and `parity/`. How this plan uses them:

- `talia-rpc`: only `talia-server` depends on it. It copies `RpcTable` into the router once.
- `talia-store`: `Store::write(closure)` for one transaction on the writer thread, `Store::read(closure)` for a snapshot on a reader. `talia-server` opens it before it assembles the features and provides it as a service (`needs::<Store>()`), as it does with `ServerOptions` and `Env`.
- `talia-prims`: the real clock and random ids; `talia-server` wraps them in the kernel's `Clock` and `Ids` (`needs::<Env>()`).

### Orchestration core

| Crate | Does | Uses | Size |
|---|---|---|---|
| `talia-fold` | Applies events to the read tables (SQL, inside the caller's transaction) and to `ThreadRecords` in memory (`Overlay`); places turn items | store | 4,000 |
| `talia-log` | `EventSink` and `Outbox`: event log, receipts, effect rows, guards, live publishing | store, fold | 4,000 |
| `talia-engine` | `Dispatcher`: receipt check, locks, call the handler, commit. Effect workers for four lanes. Reactor runner | | 3,000 |
| `talia-reads` | `Reads`: records of a thread by filter, control reads, recovery reads | store | 5,000 |
| `talia-rules` | Pure helpers several handlers share: run and queue predicates, titles, mailbox texts, user-facing errors | | 3,500 |

### Commands

| Crate | Does |
|---|---|
| `talia-cmd-thread` | create, visit, archive, delete, settle, snooze, pin, tags, modes, metadata, model selection |
| `talia-cmd-message` | `message.dispatch`: guards, mode choice, start now or queue or steer |
| `talia-cmd-queue` | `QueueControl`: next queued run, unread steers, promote, reorder, cancel, edit; the run-ended reactor |
| `talia-cmd-control` | interrupt, stop, answer a request, settle background work, rollback request |
| `talia-cmd-fork` | fork, merge back, provider switch, the handoff branches of a start |
| `talia-cmd-delegation` | delegated tasks, completions, wakes, recovery; `DelegationHooks` |
| `talia-launch` | `launchThread`, prepared runs, worktree setup |

### Running a turn

| Crate | Does | Uses |
|---|---|---|
| `talia-turn-start` | `TurnStarter`: loads a stored run, picks or opens the session, builds the prompt; effects `provider-turn.start` and `.restart` | |
| `talia-run` | `RunExecutor`: baseline, prompt, adapter events to domain events, text streaming, the run's final events | |
| `talia-sessions` | `Sessions`, `PolicyResolver`; idle release; steer, interrupt, respond and detach effects | |
| `talia-recovery` | Phase Recover: ends what the last process left open; the orderly shutdown | |
| `talia-checkpoints` | `CheckpointScopes`; capture and rollback effects, diffs | git |
| `talia-claude-events` | Claude's messages to `AdapterEvent`s, as a state machine without I/O | claude-cli (types) |
| `talia-claude` | `DriverFactory` for Claude: options, open, start, steer, interrupt, permission requests | claude-cli, claude-events |

### What the client sees

| Crate | Does | Uses |
|---|---|---|
| `talia-server` | Binary: options, ownership, the feature list, HTTP listener, `/ws` | rpc, all features |
| `talia-auth` | Pairing, sessions, cookies, socket tickets, scopes; provides the session check for `/ws` and HTTP | store |
| `talia-web` | Web app files, environment descriptor, attachments and assets | |
| `talia-settings` | `SettingsReader`, keybindings, secrets, their methods and config parts | |
| `talia-config` | `subscribeServerConfig`, `serverGetConfig`, lifecycle events, probe | |
| `talia-providers` | Instances, Claude probe and models, `AdapterCatalog`, provider config part | claude-cli |
| `talia-projects` | `ProjectFolders`, project store and `projects.mutate` | store |
| `talia-shell` | Thread list rows, `subscribeShell`, HTTP shell snapshot | store |
| `talia-timeline` | History pages and the snapshot of one thread | store |
| `talia-thread-stream` | `subscribeThread`, `getThreadProjection` | timeline |
| `talia-placeholders` | Boot answers for unbuilt methods | |
| `talia-vcs` | `subscribeVcsStatus`, branches, worktree list | git |
| `talia-mcp`, `talia-threads` | Tools for agents; send, wait and interrupt between threads | |

Two crates per side is deliberate where a file is large and its halves do not talk: `ClaudeAdapter.ts` (18,472 lines) splits into a pure mapping and a process side, and the stream crates sit on top of the read crates.

## One command, step by step

`message.dispatch` from the client, while nothing runs:

1. `talia-server` decodes the frame; the method handler for `orchestration.dispatchCommand` (in `talia-engine`) decodes the payload into a `Command` and calls `Dispatcher::dispatch`.
2. The engine looks up the receipt. A known command id returns the stored result, or its stored refusal (O:19306-19396).
3. It takes the locks for this command type (below), then checks the receipt again.
4. It builds `Decide` and calls the handler. The handler reads, emits `run.created`, `message.updated`, …, and one `provider-turn.start` effect.
5. `EventSink::commit_command` runs **one closure on the writer thread, in one transaction**: reserve the receipt; place turn items; insert the events; fold them into the read tables; insert effects; cancel effects; finish the receipt.
6. After the commit, still in commit order: publish the events to subscribers, wake the lanes, signal cancelled effects. Then the locks are released and the caller gets the sequence.
7. A worker of the `turns` lane claims the effect and calls `TurnStarter`. A run that ends is seen by the queue's reactor, which starts the next one.

A refusal is stored with `commit_rejected`, except for errors that say "try again later" (`SteerBlockedByQuestion`, storage errors).

## Concurrency and transactions

- **One writer.** Only the store's writer thread writes. A transaction is one closure and contains no await, so two transactions never interleave and `SQLITE_BUSY` cannot come from talia itself.
- **Readers** use snapshots on other connections. A read made after a write returned sees that write.
- **Decisions are serial per thread**, by the thread lock, not by the database. A handler's reads are therefore still true at commit, except for what running turns write. For those there are guards.
- **Turns do not take the thread lock** for streaming. They use `EventSink::write` with a `Guard` that is checked inside the transaction: "the run is still on this attempt with this status". `committed: false` is a normal answer and means the state moved on.
- **Order of locks**: import, message intake, subagent parent, then thread. Archive and delete take a whole tree, ancestors first; a fork holds the source and the deletion lock (O:19778-19872). Nobody takes a parent's lock while holding a child's (O:20038-20040). `Dispatcher::dispatch` takes locks, so it is never called while holding one; inside a decision it is `cx.nested`.
- **Publishing** happens on one path in commit order. A subscriber registers first, reads the log up to the current sequence, then drops live events it has already seen. Client subscriptions are bounded and end with an error when they fall behind; reactors are not.
- **Batches.** Upstream groups streamed provider events into one transaction (`ProviderCommitBatch.ts`). talia starts without: a write per event. The place for it is inside `talia-log`, behind the same trait.
- **Effects** are at least once. The effect id makes storing one twice harmless; handlers must tolerate a repeat. After a crash, effects for a dead agent process are cancelled and the others run again.
- **Blocking work** (SQLite, large JSON, hashing files) stays off tokio's workers.

## Two JSON forms

Upstream stores a record without its undefined keys and sends the same record with `null` for them. `talia_contracts::stored::with` chooses the stored form. `talia-log` and `talia-fold` use it; RPC answers do not. Rows are compared byte for byte with upstream's, so this is checked by the first parity test.

## Known gaps in the interfaces

- `InternalCommand` leaves out guest shares, pull request watches and the `*_request.record` cards. Their owners add them.
- `Reads` has the methods the first turn needs. `RecordFilter` leaves out `subagentRemoteResult` (linked environments).
- `SessionRuntime` omits MCP, sign-in and workflow calls.
- Scopes are strings in `ClientSession`; which method needs which is `auth/RpcAuthorization.ts` and belongs to `talia-auth`.
