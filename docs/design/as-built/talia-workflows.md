# talia-workflows

Upstream's own workflows (`apps/server/src/workflows/`, `docs/user/workflows.md`).
Not Claude's `Workflow` tool (`orchestration.getWorkflowScript`, `stopWorkflow`).

## What a user has upstream

A switch (Settings → Labs → Workflows, off by default); definition files in `<base
dir>/workflows/` that call `T3.workflow(name, {version, payload, …}, body)`; a page to read and
edit them and to watch, resume and cancel runs (it cannot start one). Runs are started by
schedules, webhooks, issues, pull requests, other runs, `t3 workflow start` and an MCP tool.

## Running code (security)

A definition is a program. The server runs it with its own user's rights, outside any agent's
permissions: a `step` may start any command, and `workflows.saveDefinition` (scope
`terminal:operate`) writes a file the server then runs. Upstream does the same, in its own
process. talia runs the files in a `node` child process (Node 22.18 or newer on `PATH`, or
`TALIA_NODE`). Without one, or with an older one, only workflows do not run: the page says which
in one sentence, and it is looked for again every 15 seconds. For a review before a merge:

- `src/exec.rs` and the script it starts, `host/host.mjs`: runs and writes code.
- `src/hooks.rs`: a route without sign-in; the URL's token is the key. It also takes a scheduled task's hook
  and hands it to `talia-schedules` (`TaskHooks`), which checks the token there.
  The token is checked before the body is read, and again when the request is delivered. Upstream reads
  the body first; a sender sees the same answers.
- `src/runs.rs`: deletes a run's waits, preview, pool places and journal when it ends.
- `src/prune.rs`: deletes old skipped runs, with their steps, marks, references and journal.
  Only runs that nothing invoked and that invoked nothing, ended an hour ago or more, past the
  newest `workflowSkippedRunsKept` of their workflow, and only while the settings say workflows
  are on. One transaction dates the runs (`engine_pruned_at`, which deletes nothing) and one per
  workflow deletes, as upstream commits per workflow.
- `src/triggers.rs`: deletes the next-time row of a trigger no file defines any more.
- `src/pools.rs`: deletes one place row when a body leaves its `within`.
- `src/signals.rs`: `expire_mail` deletes undelivered mail and signal receipts past their time.
- `src/forge.rs`: `issues.create`, `issues.comment`, `issues.setState`, `pullRequests.comment` and
  `pullRequests.act` change things on a forge with the server's sign-ins. Only a definition file
  reaches them, from a step, and a step is not tried again unless it asks to (`retry`).
- `src/linked.rs`: agent steps on another machine, over the user's link: it registers a project
  there, starts, reads and stops threads, with full access up to what the link allows.
- `src/turns.rs`: starts and continues agents' threads and interrupts their turns. It reaches
  nothing a definition could not already: the file runs as the server's user.

## What works

- The switch, the folder (watched; `TALIA_WORKFLOWS` names another folder or one file),
  `workflows.subscribe`, `.counts`, `.get`, `.about`, `.getDefinition`, `.saveDefinition`,
  `.deleteDefinition`, `.resume`, `.cancel`.
- The MCP tool `t3_workflow` (`src/agent.rs`, the kernel's `WorkflowRuns`): runs with filters and
  paging, start, resume, cancel, signal, withdraw, hooks with their secret paths, and the key-value
  store (its table is read and written). A signal from the tool is what upstream's passes: it
  grants no pool place; on the wait of an `ask` it answers that question, checked as a person's
  answer is, and names the outside client, or nobody for a thread. `withdraw` closes only a
  question.
- `POST /api/hooks/wf-<workflow>.<name>/<token>`: upstream's ids, answers, delivery keys,
  60 runs a minute, 1 MiB. What the account service of Talia Connect sends again is the same run (its
  id comes after the workflow's own key and the sender's id). As upstream, a workflow's hook has no
  lasting address there and no age limit. Every hook of the server (a task's too) also answers with a slash at
  the end. A request refused before its body came is answered at once and the body read away, up
  to 32 MiB and 15 s (2 s with nothing arriving), so that its sender gets the answer and no broken connection. Upstream's
  router does that for a slash on every route, and also takes `//` and other letter cases for
  the same address; talia does not.
- Between runs: `signal`, `signalAll`, `withdraw` (`src/signals.rs`: a signal nothing waits for
  is kept for the wait that opens later), `invoke` (the child's end signals the parent), `start`,
  `cancel`, `runs` and `store`. Cancel cancels the children a run has not waited out.
- Waiting: `sleep`, `wait` and `ask`, and
  `workflows.answer`. A waiting body holds its call to the server open; the wait is a row and
  the time a sleep wakes at is journalled, so another pass goes on where it was (`src/waits.rs`).
  A timeout ends at its time, not at the next sweep as upstream's does.
- Pools (`src/pools.rs`): `within` and a workflow's `concurrency`. A queued step is a wait only
  the pool ends; a pause gives the places up and a resume takes them back ahead of the queue.
- `every` and `daily` (`src/triggers.rs`, the next-time arithmetic of `talia-schedules`, the
  server's clock), looked at with each sweep, every 15 seconds. A time missed while the server
  was down runs once, however long ago; a daily time more than ten minutes late is skipped.
- `issues.opened` and `pullRequests.opened` (`src/opened.rs`): each minute, with the server's
  sign-ins, the project's listing; a run for each item opened since the trigger's mark, keyed by
  its address. The first look only sets the mark; a look that could not read everything leaves it.
- `issues.list`, `.read`, `.comment`, `.setState`, `.create` and `pullRequests.list`, `.read`,
  `.comment`, `.act` in a step or `onEnd` (`src/forge.rs`, the tracker's and host's own calls by
  name). A refusal is a `WorkflowForgeError` the step can catch, with the service's error as its
  `cause`. `pullRequests.wait` is a wait with
  `watch_json`; the sweep looks once a minute and ends it where upstream's `standingOf` says
  (compared with upstream in `tests/fixtures/standing.json`). Unlike upstream, a check that the base
  branch requires and the head does not list yet counts as pending in a wait on checks, as in the
  watch of pull requests (`talia-pull-requests.md`; github.com only), and so does a branch whose required
  names could not be read; a required one that has failed still ends the wait at once. A required check that has not come 15 minutes after nothing else runs ends the
  wait with `checks: "pending"`, never `"passing"`; that time is in memory, so a restart begins it anew.
- Old skipped runs are deleted by the sweep (`src/prune.rs`); their keys stay, so the same
  issue or delivery starts no run again. An ended run's journal goes when it ends, all but the
  row that says it began here, which every run that is not deleted keeps.
- `agent` and `agent.try` (`src/turns.rs`, the rounds in `host/host.mjs`): a new thread in a
  project (its default model, the fallback while that account is used up) or `thread` continued,
  `returns` with two corrections, `quiet`, `timeout`, one retry of a turn that died, the pause.
  The command, message and thread ids derive from the step's key, so a restart between launching
  and recording starts no second agent. The watch of a turn is a wait with `watch_json`, taken up
  again after a restart, following the run the server went on with. A cancel stops the turns the
  run started, and no later one in the thread; one that was still starting is stopped once it is
  recorded. A stop is asked once, four at a time; what did not get through is asked again every
  30 s by a loop of its own, and a final refusal (unlinked, thread gone) is logged and left.
- `agent` with `environment` (`src/linked.rs`): the same step on a linked machine by that machine's
  `t3_thread_*` tools, tried again through a dropped route, one thread across a restart
  (`clientRequestId`), stopped by a cancel. An answer with a blank or missing id or status is
  refused. A machine out of reach says nothing about its turn: `agent.try` goes on watching for four
  rounds of tries in a row (over four minutes), counted anew once the turn was seen at work, and then
  fails as `unreadable`, which stops nothing and starts no second turn (upstream 836b26f38 and
  b70105407, newer than the pin). Not tried against a second real server.
- Runs: `step` (retries) and `step.try`, `title`, `tags`, `subject` (a URL, an issue, a pull request or a thread), `stop`, `skip`,
  `onEnd` (retried), a failed step pauses the run, resume by hand or after 5, 20, 80 minutes,
  cancel, replay after a restart. The cancel of an agent step waits while a restart owes the step's
  turn a continuation, also in the moment between a try that failed and the next one.
- What a run touched (`src/references.rs`): the item that started it, its subject, and each issue
  and pull request a step or a wait read or acted on, under one key however it was named.
- A run's start, pause, resume, end and questions go to the milestone hub once the write is in
  (`runs::announce`), so clients outside a thread can follow them (`talia-milestones.md`).

The host asks before anything that must happen once, and the server answers from the tables and
`talia_workflow_journal` (upstream replays from Effect's `cluster_*` tables, which talia cannot
read). A run another server began is held, not replayed. On a database upstream's server used too,
without the import, a run the sweep dated still has its rows in `cluster_messages` and
`cluster_replies`, and upstream no longer clears them; they start nothing.

## The host's process

Upstream has bodies in its own process; a second process adds ways for a step to run twice.

- A late answer refuses its caller only. Nothing ends the host for being late: a step that
  never returns holds it until the switch is turned off.
- Requests go on descriptor 3 (`/bin/sh` moves them there); a step's program has no stdin.
- A line ends at a newline byte only: `node:readline` also ends one at U+2028 and U+2029, which
  lost the message and hung its run. The server escapes the two as well. A line the host cannot
  read fails the call or request it names; one that names none pauses every run under way and
  ends the host.
- A new server ends the process group its predecessor's host left, when a process of it carries
  that host's mark (`workflow-host/group` in the state folder). On macOS the mark is read through
  `sysinfo`; macOS does not show the environment of its own programs, so a group of which only
  those are left (the `node` host gone) stays.
- A step under way is not interrupted: a saved definition, the switch and a server stop let it
  end and keep its result, as upstream's uninterruptible activities do. What can still run it, and
  what it wrote, a second time: the switch or a stop while it takes more than 10 s longer (its host
  then ends), a server or host that dies before the result is kept (upstream too), and a write
  whose answer was lost, when the paused run is resumed (upstream too).
- Turning the switch off closes the host for good; a later request starts no other.
- After a host dies the files are loaded once, and a pass is stale only when its text changed.

The tests of these run a real Node.js and pass without one, except where `CI` is set.

## What surprised

Cancel ends the run at once but does not interrupt the step under way: the cleanup waits for it.
An agent's turn is the exception: it is interrupted.
Agent steps have no events of their own: they are ordinary threads and turns.

## Missing

- `workflow start` with the session it would make, so only a webhook or `t3_workflow` starts
  a run.
- In a definition: the Issue and PullRequest payload schemas.
- An agent step in a linked environment neither shows its issue there nor notes what its thread
  linked.
- A store transaction is a lock in the host, so a write made through `t3_workflow` meanwhile is
  not held back.
- The `workflow` CLI.
- No 403 for upstream's managed policy `webhookTasks`: talia has no managed policy.

## Compared with upstream

Parity scenarios `23-workflows` (lists, definitions), `24-workflow-runs` (webhook, ends,
pause, resume, cancel, restart in a step; answers and tables) `26-workflow-asks`
(questions, sleep, timeouts), `27-workflow-parts` (signals, store, invoke, start, cancel) and
`28-workflow-pools`, `29-workflow-times`, `29-workflow-agents` (a scripted Codex; `returns` not
compared: how it asks again is a matter of speed) and `29-workflow-opened` (`issues.opened`
against the walk's scripted GitHub, a restart before each new issue; `pullRequests.opened` is
not compared, its tests read listings written after `fireOpened` and `WorkflowForge.ts`).
Pruning is not compared: it needs an hour to pass. Walk steps "a workflow file", "a workflow run" and "a workflow's
question". Not compared: the route's 405, 413 and 429 answers.
Not tried: a Node.js other than 26 and this machine's 22.21; macOS.

One difference on purpose: a file without `import` or `export` (the page's template is one) loads as
CommonJS. Upstream knows that by the name `module.exports` on the loaded module, which Node.js gives
only since 23, so on Node.js 22 upstream refuses every such file ("The default export is not a
workflow…"). The host asks the format Node.js loaded the file with, which is the same on both.
