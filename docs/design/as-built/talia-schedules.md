# talia-schedules

## What exists

- `scheduledTasks.subscribe`, `upsert`, `setEnabled`, `delete` and `runNow`, on upstream's `scheduled_tasks` table, with its ids, checks and refusals.
- `schedule.rs`: once, interval and fixed-time (daily or by weekday) schedules in the server's time zone, over summer-time changes.
- The poll, every 5 s. A due task starts a thread (in the project folder, a new or an existing worktree) through the kernel's `ServerLaunches` (`talia-launch`), or sends into its thread through `CommandIntake`. A worktree strategy is saved and fired as `root` for the No project folder and for a plain folder with no repository under it. One run per task. Missed slots, gate scripts, a copy that is still queued, held or unread, and promoting a queued copy into the running turn are as upstream's.
- `outcome.rs`: the turn of each run is followed to its end; it fails the run when the turn fails or ends without reading a steered prompt. A one-time task whose turn completed is removed.
- At the start (`Phase::Recover`): a run caught between claim and record is run again only if none of its commands was accepted, a first run's thread is bound, and unfinished turns are followed again.
- The effect `scheduled-tasks.cleanup` removes a deleted thread's tasks.
- The port `ScheduledTaskTools` (in `talia-kernel`) for the agent tools: list, save, delete, run now.

## Webhooks

`src/webhook/`: a task's URL `/api/hooks/<task>/<token>`, `rotateWebhookToken`, the delivery log and its two calls,
signatures, filters, replay and coalescing keys, the limits, and runs that outlive the request. The route is
`talia-workflows`' (it answers both kinds of hook and hands a task's on through `TaskHooks`); the signing secret
is collected by `talia-mcp` (`SecretRefs`).

For a review before a merge, everything that gives access:

- `webhook/verify.rs`: the token and signature checks. `webhook/trigger.rs`: the order they are made in.
- `webhook/route.rs`: what a sender is told. `talia-workflows/src/hooks.rs`: the route, without sign-in.
  `TaskHooks::refused` answers a wrong address or token before the body is read.
- `webhook/template.rs` (what of a request reaches the agent, and which headers are redacted) and `webhook/log.rs`.
- What a request says of the account service of Talia Connect counts only as `RelayHooks::delivery` found it signed
  (`HookRequest::relayed`, set by the route): its id, and when the service had it.
- `service.rs` `webhook_of` and `rows.rs` `webhook_credentials`: how the token and secret are kept.

While the machine is linked, a task's `url` is its lasting one at the account service (`RelayHooks::address`). It is put
in when a task is shown (`put_urls`) and never kept, so it goes with the link. Whoever follows the list is told when the
address may have changed; upstream tells it at the next change of a task.

A delivery that the service passed on is remembered for 48 hours in `scheduled_task_webhook_relay_deliveries`, since the
service sends it again when it hears no answer. Upstream claims it at the start and gives the claim back when nothing
came of it. Here it is written in the transaction that decides what becomes of the delivery: a stop in between leaves
nothing that says it was had, and a repeat beside one that is put off is not taken for done. What is remembered in the end
is the same (`webhook.json` has the table after each step). An accepted delivery that is not gathered runs from memory: if
talia stops before it began, it is lost, as upstream.

Limits upstream does not state: a prompt is rendered only until it is past refusing (a deeply nested value is
thousands of times its request written out), a replay or coalescing key only to 16 MiB (past that the request
has no key and runs). `tests/it/webhook_limits.rs` is upstream's tests of the rate limit, the full queue, one
request sent twice at once and a held delivery across a restart.

A wanted difference: an agent's `schedule_task` cannot move where a task with a gate script runs (`talia-mcp`): no
binding or unbinding, no mode that binds it at its next run, no `create` again under its key. The script runs unattended in
the bound thread's folder, else the project's, so moving it could have the agent's own `./check.sh` run. Not covered, as
upstream: the files of the folder, which agents working there can change (the form says to name a script by its full path);
`t3_worktree_handoff` by the bound thread's agent and `t3_project_update` of the folder, which move it. A child that a
script leaves running as it ends is not stopped.

## Proof

`tests/upstream/regenerate.sh` writes all five files from upstream's own code; `cargo test` needs no Node.

- `schedule.json`: a few thousand next-run, equality and missed-slot cases of `Schedule.ts`, 2015 to 2025 (later years differ by the time zone data of the two machines).
- `tasks.json`: saves, pauses and deletes through `ScheduledTaskService`: answers and rows.
- `runs.json`: 10 scenarios of the same service with the launch and the send replaced: what it asks of them and the rows after every step.
- `recovery.json`: 128 interrupted rows and what upstream's startup leaves of them.

- `webhook.json`: templates, redaction, filters, signatures, and six scenarios of the same service's deliveries, two of
  them with an account service.
  Parity `33-webhooks` sends requests to both servers.

Only in Rust: gate scripts with a real shell, the time limit, one run at a time, the port. `talia-server/tests/it/first_turn/scheduled.rs` runs a task through the server with the scripted `claude`, and once after a restart.

## Missing

- The agent tools are `talia-mcp`'s (`tools/schedules.rs`), over the port; who may see and change a task is checked there.
- Webhooks: no managed policy `webhookTasks`. A delivery does not join the trace of the account service.
- `moveThreadTasks`: nothing in talia moves a thread to another project yet. A run does follow a thread that has moved.
- `blockedByPolicy` on a listed task.
- Restart continuations and the restore of a removed worktree are not built in talia, so a gate script of a thread whose worktree was removed runs in the project folder, as upstream's does before the run.

Not compared with upstream: the words of a failed launch or send (they are `talia-launch`'s and the engine's), and of a gate script that cannot be started. Promoting a queued copy and waiting on a fresh session's background work are ported from the code but no test reaches them.

## Surprises

- Upstream has no cron schedule. The kinds are `interval`, `fixed_time`, `once` and `webhook`.
- A run's history is only the last run on the row (and the thread itself).
- `shell: true` with the script as the only argument runs it as `/bin/sh -c <script>`.
- A new thread that is gone when a continued task binds it takes the task with it.
- The scheduler sleeps before its first poll.
