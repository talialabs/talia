# talia-workflows

Upstream's own workflows (`apps/server/src/workflows/`, `docs/user/workflows.md`).
Not Claude's `Workflow` tool (`orchestration.getWorkflowScript`, `stopWorkflow`).

## What a user has

- A switch: Settings → Labs → Workflows (`workflowsEnabled`, off by default).
- Files in `<home>/workflows/` (`.ts .mts .js .mjs`): JavaScript that calls `T3.workflow(name,
  {version, payload, returns, triggers, asks, concurrency, resumeAfter, onEnd}, body)`.
- The Workflows page (command palette): definitions to read, edit, delete; runs with steps and
  results; "Needs you" (open questions); resume and cancel. It cannot start a run.
- A run is started by a schedule, a webhook, a new issue or pull request, another run
  (`invoke`), or `t3 workflow start` / the MCP tool `t3_workflow` (not shown to agents' threads).
- A body is replayed after a restart; what has been done is journaled and not done again.
  Steps: `step` (code), `agent` (a thread does it), `ask` (a person), `wait` (a signal),
  `sleep`, `invoke` (a child run), `within` (a pool); `title`, `tags`, `subject`, `stop`, `skip`.
  A failed step pauses the run (retried after 5, 20, 80 minutes; agents wait for a person).

## Running code (security)

A definition is a program. The server runs it with its own user's rights, outside any agent's
permissions: a `step` may start any command, and `workflows.saveDefinition` (scope
`terminal:operate`) writes a file the server then runs. Upstream does the same, in its own
process. talia has no JavaScript engine, so it runs the files in a `node` child process, which
needs Node 22.18 or newer on `PATH`. All of that is `src/exec.rs` (read it before a merge) and
the script it starts, `host/host.mjs`. Rust keeps the state: tables, journal, waits, threads.

## Stored

`workflow_runs, _steps, _waits, _mail, _marks, _signals, _triggers, _hooks, _store,
_run_references, _pool_places, _opened_run_receipts` (upstream's migrations, in `talia-store`).
Upstream replays from Effect's `cluster_*` tables, which talia cannot read or write: talia has
its own `talia_workflow_journal`, made on first use. A run another server began is held.

## Calls

All ten are missing: `workflows.subscribe` (stream), `.counts` (stream), `.get`, `.about`,
`.answer`, `.resume`, `.cancel`, `.getDefinition`, `.saveDefinition`, `.deleteDefinition`.
Also missing: `POST /api/hooks/wf-…/{token}`, the `t3_workflow` tool, the `workflow` CLI.
There are no orchestration events of its own: agent steps are ordinary threads and turns.

## What talia has to build on

- `talia-schedules`: `schedule.rs` (next times, missed slots) for `every` and `daily`. It has
  no webhooks. `talia-launch` / `ServerLaunches`, `CommandIntake` for an agent's threads and
  messages; `talia-store` for the database; `run.output.submit` for an agent's data.
- `talia-cmd-delegation` is not used: upstream's agent steps launch threads themselves.
- Issue and pull request triggers need the trackers (`issues.list` is a placeholder) and
  pull request listing (`talia-pull-requests`).

## Slices

1. Lists, definitions (read, save, delete, watch), the page. Nothing runs.
2. Runs to their end: steps, results, failures, retries, stop, resume, cancel, restart.
3. Triggers, waits, signals, questions, agents, sleeps, pools, child runs.
4. The rest.

## Missing

Everything above; this file says what exists as slices land.
