# talia-schedules

## What exists

- `scheduledTasks.subscribe`, `upsert`, `setEnabled`, `delete` and `runNow`, on upstream's `scheduled_tasks` table, with its ids, checks and refusals.
- `schedule.rs`: once, interval and fixed-time (daily or by weekday) schedules in the server's time zone, over summer-time changes.
- The poll, every 5 s. A due task starts a thread (in the project folder, a new or an existing worktree) through the kernel's `ServerLaunches` (`talia-launch`), or sends into its thread through `CommandIntake`. One run per task. Missed slots, gate scripts, a copy that is still queued, held or unread, and promoting a queued copy into the running turn are as upstream's.
- `outcome.rs`: the turn of each run is followed to its end; it fails the run when the turn fails or ends without reading a steered prompt. A one-time task whose turn completed is removed.
- At the start (`Phase::Recover`): a run caught between claim and record is run again only if none of its commands was accepted, a first run's thread is bound, and unfinished turns are followed again.
- The effect `scheduled-tasks.cleanup` removes a deleted thread's tasks.
- The port `ScheduledTaskTools` (in `talia-kernel`) for the agent tools: list, save, delete, run now.

## Proof

`tests/upstream/regenerate.sh` writes all four files from upstream's own code; `cargo test` needs no Node.

- `schedule.json`: a few thousand next-run, equality and missed-slot cases of `Schedule.ts`, 2015 to 2025 (later years differ by the time zone data of the two machines).
- `tasks.json`: saves, pauses and deletes through `ScheduledTaskService`: answers and rows.
- `runs.json`: 10 scenarios of the same service with the launch and the send replaced: what it asks of them and the rows after every step.
- `recovery.json`: 128 interrupted rows and what upstream's startup leaves of them.

Only in Rust: gate scripts with a real shell, the time limit, one run at a time, the port. `talia-server/tests/it/first_turn/scheduled.rs` runs a task through the server with the scripted `claude`, and once after a restart.

## Missing

- The agent tools themselves (`schedule_task`, `list_scheduled_tasks`, `delete_scheduled_task`, `run_scheduled_task_now`): `talia-mcp`'s, over the port. Upstream's checks of who may see and change a task are in `OrchestratorMcpService.ts`, not in the port.
- Webhook triggers: saving or resuming one is refused; a stored one is listed, its URL is not served. `rotateWebhookToken` and the delivery methods are still placeholders.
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
