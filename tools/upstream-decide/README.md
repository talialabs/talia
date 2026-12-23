# upstream-decide

Runs one command through upstream's own orchestrator, on a database you prepare, and writes down
what the decision read and what it produced. The tests of the `talia-cmd-*` crates load the result.

    tools/upstream-decide/run.sh <cases.mjs|cases.json> <out-dir> [--only <name>]...

It writes `<out-dir>/<name>.json` per case, about a second each. Ids and the clock are the same in
every run, so the files can be committed and a second run shows no difference. Exit code 1 means a
case could not be run (a preparation step failed); a refused command is a result. `example.mjs` has
four cases to copy from.

## A case

A case file's default export (or the JSON) is a list of these. It is plain data.

| Key | |
|---|---|
| `name` | also the file name |
| `prepare` | steps before the command, below |
| `command` | the command to decide, as the client sends it. Commands only the server sends (`run.output.submit`, …) are passed on undecoded: write what the schema would decode to, except that a string under a key ending in `At` is read as a time |
| `watch` | instead of `command`: steps to watch, for what the orchestrator does by itself (a queued run that starts). See below |
| `tool` | instead of `command`: a call of `delegate_task`, `task_status` or `task_cancel`, `{ name, arguments, caller }`. `caller` may have `threadId` (default `thread:parent`), `providerInstanceId` (`claudeAgent`) and `capabilities` (`["orchestration"]`) |
| `catalog` | with `tool`: what the providers report of themselves, a list of `ServerProvider` |
| `during` | with `tool`: steps performed while the call runs, for one that waits |
| `log` | `true`: `before.tables` also has the stored events and the receipts of commands, for a case that repeats a command |
| `limit` | runs it under a `DispatchModeLimit` |
| `providers` | agents by instance id, default `{ claudeAgent: {} }`. Each may have `driver` (default: the id), `capabilities` (changes to the driver's real ones, by section: `{ turns: { supportsActiveSteering: false } }`), `selectionTransition` (default `{ type: "apply_on_next_turn" }`), `needsOwnTurn`, `reportsSteerAcceptance`, `backgroundWork` (its sessions always have some), `continuationKey` (instances with the same key continue each other's native threads; default: a key of its own) |
| `settings`, `managedPolicy` | server settings over the defaults of the harness; a managed policy document |
| `tables` | names of tables to add to `before`, or `"all"`: every table with rows that a decision may read |
| `threads` | `false` leaves `before.threads` out (for tests that load the tables) |
| `reads` | `false` leaves the reads out |
| `agentCalls` | with `watch`: `true` adds the calls the agent got meanwhile, as upstream's stub describes them |

The steps. After each one, the orchestrator's own reactions (a queued run that starts) have finished.

| Step | |
|---|---|
| `{ project: id }` | a project's row, in the folder the threads use |
| `{ dispatch: command }` | must succeed, unless `mayFail: true` is beside it; `limit` as above |
| `{ advance: ms }` | the clock starts at 1970-01-01T00:00:00Z and moves only here |
| `{ work: true }` | runs the due effects with upstream's worker: starts the turn, captures checkpoints. Without it a dispatched run stays `starting`. The agent is upstream's stub and accepts every call. `{ work: 1 }` runs only the first of them |
| `{ hear: type }` | upstream's `DelegatedTaskQuestionReactor` hears the last stored event of this type; it hears nothing by itself. What a watched case heard is in its `heard` |
| `{ emit: [name, threadId, ...args] }` | the agent of the thread's latest turn reports something. The names are those of `testkit/story/ProviderEvents.ts`: `turnRunning`, `assistantMessage`, `turnCompleted`, `turnFailed`, … |
| `{ restart: true }` | the server stopped and starts again: upstream's repair of cut-off runs. The orchestrator of the case lives on, but does not hear of it |
| `{ recover: true }` | what the start does next for delegated tasks (`recoverDelegatedTasks`); `[threadId, { completedRunId }]` or `{ sourceRunId }` does it for one thread |
| `{ refuse: [threadId, why] }` | the agent of the thread takes no turn, for this reason, until `why` is `null`. The server tries again: `advance` the clock and `work` |
| `{ events: [event, …] }` | domain events as they are on the wire, stored directly; `id` and `occurredAt` may be left out. For states that are hard to reach |
| `{ run: [threadId, runId, changes] }`, `{ task: [threadId, taskId, changes] }` | the run or the delegated task is stored again with these fields changed. With `unheard: true` beside these or `events`, the orchestrator does not react: the server stopped before it could |
| `{ sql: text }` | for what nothing else reaches |
| `{ holdCompaction: threadId }` | a background compaction of the thread's session is being made |

A finished run: `dispatch` a message, `work`, `emit` `turnRunning`, `emit` `turnCompleted`, `work`.

## The output

| Key | |
|---|---|
| `now` | the clock during the decision |
| `providers` | the case's, with every agent's driver and full capabilities |
| `before.threads` | every thread's records (`getThreadProjection` without `visibleTurnItems` and `updatedAt`), as `ThreadRecords` has them |
| `reads` | the projection store calls of the decision in order, with arguments and result: which fields and which filter, and the rows the filter left. Reads through other services (receipts, projects) are not here |
| `result` | `{ ok }`, or `{ error }` with `tag`, `message`, `cause` and the other fields |
| `plan` | **what the handler decided**: the input of `EventSink.commitCommand`. Compare a Rust `Plan` with this. `null` when nothing was committed |
| `events`, `effects`, `receipt` | the rows this command stored, as SQLite has them. Turn items were placed by then, so their `ordinal` differs from the plan's |
| `cancelled` | effect rows of earlier commands that this one cancelled |
| `later` | rows written by reactions to the command |

With `watch` the output has no `result`, `plan`, `receipt`, `cancelled` and `later`. `events` and
`effects` are all rows added, `reads` all reads, and `writes` every call that stored events without a
command, in order: `method`, its input, and `readsBefore`, how many reads came first.

With `tool` the output has `tool`, `catalog` and `during` as given; `result` is `{ ok }`, encoded for
the agent, or `{ error: { code, message } }`; `writes`, `events` and `effects` are those of `watch`.
The tool runs in upstream's `OrchestratorMcpService` without what this needs outside the
orchestrator: worktrees, linked environments, schedules and secrets.

`/workspace` stands for the folder of threads without a worktree, which has a random name.

## Comparing in Rust

Event ids and the ids of new provider sessions are random in upstream. Give the handler an `Env`
whose `UuidSource` hands out the ones in the answer (the end of each event's `id`, in order), or
replace them on both sides. `now` is the clock.

## How it works

`decide.mjs` builds the layers of upstream's story tests (`testkit/ProviderReplayHarness.ts`): the
real stores on an in-memory database, no effect worker. Reads are logged by wrapping the projection
store, the plan by wrapping `commitCommand`. Random bytes come from a fixed stream that starts again
for each case. Nothing is written into the checkout, and no server is started.
