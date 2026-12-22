# talia-workflows

Upstream's own workflows (`apps/server/src/workflows/`, `docs/user/workflows.md`).
Not Claude's `Workflow` tool (`orchestration.getWorkflowScript`, `stopWorkflow`).

## What a user has upstream

- A switch: Settings → Labs → Workflows (`workflowsEnabled`, off by default).
- Files in `<base dir>/workflows/` (`.ts .mts .js .mjs`): JavaScript that calls `T3.workflow(name,
  {version, payload, returns, triggers, asks, concurrency, resumeAfter, onEnd}, body)`.
- The Workflows page: definitions to read, edit, delete; runs with steps and results; "Needs you"
  (open questions); resume and cancel. It cannot start a run.
- A run is started by a schedule, a webhook, a new issue or pull request, another run
  (`invoke`), or `t3 workflow start` / the MCP tool `t3_workflow`.

## Running code (security)

A definition is a program. The server runs it with its own user's rights, outside any agent's
permissions: a `step` may start any command, and `workflows.saveDefinition` (scope
`terminal:operate`) writes a file the server then runs. Upstream does the same, in its own
process. talia runs the files in a `node` child process (Node 22.18 or newer on `PATH`, or
`TALIA_NODE`). Without one, or with an older one, only workflows do not run: the page says which
in one sentence, and it is looked for again every 15 seconds. For a review before a merge:

- `src/exec.rs` and the script it starts, `host/host.mjs`: runs and writes code.
- `src/hooks.rs`: a route without sign-in; the URL's token is the key.
- `src/runs.rs`: deletes a run's waits, preview, pool places and journal when it ends.

## What works

- The switch, the folder (watched; `TALIA_WORKFLOWS` names another folder or one file),
  `workflows.subscribe`, `.counts`, `.get`, `.about`, `.getDefinition`, `.saveDefinition`,
  `.deleteDefinition`, `.resume`, `.cancel`.
- `POST /api/hooks/wf-<workflow>.<name>/<token>`: upstream's ids, answers, delivery keys,
  60 runs a minute, 1 MiB.
- Runs: `step` (retries) and `step.try`, `title`, `tags`, `subject` (a URL), `stop`, `skip`,
  `onEnd` (retried), a failed step pauses the run, resume by hand or after 5, 20, 80 minutes,
  cancel, replay after a restart.

## How

The host asks the server before anything that must happen once; the server answers from the
tables and its own journal, so a replayed body does not do it again. Upstream replays from
Effect's `cluster_*` tables, which talia cannot read: talia has `talia_workflow_journal`, made
when the switch is first on. A run another server began is held, not replayed.

## The host's process

Upstream has bodies in its own process; a second process adds ways for a step to run twice.

- A late answer refuses its caller only. Nothing ends the host for being late: a step that
  never returns holds it until the switch is turned off.
- Requests go on descriptor 3 (`/bin/sh` moves them there); a step's program has no stdin.
- A new server ends the process group its predecessor's host left, when a process of it carries
  that host's mark (`workflow-host/group` in the state folder). It needs `/proc`, so on macOS
  nothing does this yet.
- Turning the switch off closes the host for good; a later request starts no other.
- After a host dies the files are loaded once, and a pass is stale only when its text changed.

The tests of these run a real Node.js and pass without one, except where `CI` is set.

## What surprised

- Cancel ends the run at once but does not interrupt the step under way. The cleanup waits for
  it, so a step that never settles keeps the cleanup waiting until a restart.
- There are no orchestration events of its own: agent steps are ordinary threads and turns.

## Missing

- Left for later (decided 2026-12-22): triggers, waits and signals; and `workflow start` with
  the session it would make, so only a webhook starts a run.
- `workflows.answer` is registered and only refuses: no run can ask yet.
- In a definition: `sleep`, `wait`, `signal`, `signalAll`, `ask`, `agent`, `invoke`, `start`,
  `cancel`, `runs`, `withdraw`, `within`, `concurrency`, `store`; subjects other than a URL;
  the Issue and PullRequest payload schemas. Each fails with "not built".
- Triggers `every`, `daily`, `issues.opened`, `pullRequests.opened`.
- The `t3_workflow` tool and the `workflow` CLI.
- No 403 for upstream's managed policy `webhookTasks`: talia has no managed policy.
- `talia-schedules` has no webhooks yet; when it has, they share the route `/api/hooks/…` with
  this crate's `wf-` ids.

## What to build on for the rest

`talia-schedules` (`schedule.rs`, next times) for `every` and `daily`; `talia-launch` /
`ServerLaunches` and `CommandIntake` for an agent step's thread; `run.output.submit` for its
data. Upstream's agent steps do not use delegation, so `talia-cmd-delegation` is not needed.
Issue and pull request triggers need the trackers and pull request listing.

## Compared with upstream

Parity scenarios `23-workflows` (lists, definitions) and `24-workflow-runs` (webhook, ends,
pause, resume, cancel, restart in a step; answers and tables). Walk steps "a workflow file"
and "a workflow run". Not compared: the route's 405, 413 and 429 answers.
Not tried: a Node.js other than 26 and this machine's 22.21; macOS.
