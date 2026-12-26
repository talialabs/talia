# talia-settlement

What the server does by itself for the user: settling threads that went quiet
(`orchestration-v2/ThreadSettlementService.ts`), going on once a usage limit resets
(`usageLimitRecovery.ts`, `UsageLimitRecoveryWorker.ts`) and compacting an idle thread before its cache
expires (`IdleCompactionService.ts`).

| File | |
|---|---|
| `rules.rs` | which thread settles, and with what time |
| `candidate.rs`, `sql/` | the threads a sweep reads, with upstream's statements |
| `sweep.rs`, `rechecks.rs`, `links.rs` | one sweep: settle, ask about pull requests, settle |
| `service.rs`, `foreground.rs` | when sweeps run; a delegated task that resumes brings its thread back |
| `command.rs` | `thread.auto-settle` |
| `scripts.rs` | the project's settle script once a thread with a worktree settles |
| `limits.rs`, `sql/limit_*` | threads a usage limit stopped (upstream's statements) and what to do about one |
| `limit_worker.rs` | every five seconds: record that a thread waits, send the continuation once it is due |
| `idle.rs` | one timer per thread from the end of a run to the end of its cache |

## Works

- Sweeps at start, every minute, on a change of its settings, after a merge, and for one thread when what held
  it open can have ended. Terminals with a running program keep a thread open.
- Pull requests are asked through `SettlementPullRequests` (`talia-pull-requests`).
- Settle scripts: one at a time, the last open thread of a shared worktree runs it, one that was not typed yet is
  typed after a restart. `talia-vcs` types it (`SettleScripts`). Never in a folder the server that was imported
  from uses (`ImportedWork::has_folder`).
- A new message unsettles a thread: `talia-cmd-message`.
- A resumed native subagent unsettles its thread in `talia-run`'s ingestion, where every
  `subagent.updated` an agent tells is stored (the run's and the session's), as upstream's
  `ProviderEventIngestor` does. A second writer here won now and then, naming no run
  (parity 45, run 51413729360).
- After a usage limit: the user's choice per thread (the web app sends it) or the settings
  `autoResumeLimitedThreads` and `snoozeLimitedThreads`; "Continue where you left off." once the reset has
  passed, also after a restart; a continuation the limit refuses again is tried after 2, 5 and 15 minutes.
  `talia-cmd-message` checks that the continuation is still wanted. `thread.auto-settle` leaves a delegated
  thread that waits. In an
  imported home, a limited run from before the import is left to the server it came from, whether it was
  recorded as waiting or not: to continue such a thread here, send it a message (or press "Resume at reset"
  after the import). Its later limits are this server's.

- Before the cache expires (beta): a Claude thread's instance or the server says when. `/compact` is sent
  two minutes before the cache ends, at once when a scheduled task of the thread comes after that, and not at
  all when something else happened meanwhile (`talia-cmd-message` looks once more). The timers are in memory:
  a restart forgets them, as upstream does.

- A thread of the old format settles before its transcript is converted, as upstream has it: `thread.auto-settle`
  converts none (`talia-engine`), and `talia-import` waits for the first sweep (`FirstSweep`, `service.rs`). See
  `talia-import.md`, "Old threads". `talia-server`, `tests/it/legacy.rs`, against what `tests/upstream/old_settle.mjs`
  recorded from upstream's server.

- A thread does not settle in the two minutes after its continuation after a restart failed to start: the
  retry may not be stored yet (`command.rs`, `starts_again`).

## Proof

- `tests/upstream/idle.mjs`: upstream's idle service on a test clock; what it sent, when, and what it read.
  `talia-cmd-message`: the command through upstream's orchestrator (`idle-compact*`).
- `tests/upstream/`: upstream's service under Node on the worlds of `worlds.mjs`; `regenerate.sh`.
- `upstream/prove-first-minute <talia>`: 400 old threads in a home made by upstream's server, auto-settle after
  3 days, then `talia import`: both settle the same 71, with the same times. `talia-import/upstream/prove-settle`
  does the same for a small home after ten days.
- `tests/upstream/make-limit-fixtures.mjs`: upstream's candidate and wake queries and `limitRecoveryCommand`
  over made-up threads. `talia-cmd-message/tests/upstream/limited.mjs`: the continuation and every reason to
  drop it, through upstream's orchestrator. `talia-server` `first_turn/resumes.rs`: a scripted `claude` hits the
  limit and the server goes on, with and without a restart in between.
- `upstream/prove-settle-script <talia>`: both servers run a project's script at the same steps.

## Missing

- The recovery worker has no proof of its own against upstream's worker: its queries, decisions and commands
  have. Not tried: a Stop that arrives between reading and arming, and the retry under a new command id.
- Upstream's cleanup knows which settle scripts are queued. `talia-storage` keeps a worktree for a minute after its
  thread settled and while a terminal or any program is in it, which covers a script once it started.
- Threads of links (another machine's) do not exist, so nothing about them is checked beyond the fence
  `talia-vcs` applies to scripts.

## After the pin

- A thread at a usage limit whose record cannot be read is logged and passed over (upstream 3be75cfbc). One
  whose JSON is broken altogether still fails the query for all, as upstream's.

## Surprises

- `talia-terminal` closes a settled thread's idle terminals in a reactor of its own, which can come after the
  script's terminal is open and its shell still idle. It leaves `settle-…` terminals alone.
- A script of the source that waited at the time of an import is dropped by the import.

## Changes outside the crate

- `talia-kernel`: `TerminalActivity::close_on_settle`, `SettleScripts`; `talia-terminal` and `talia-vcs`
  implement them.
- `talia-cmd-message`: `message.dispatch` with `usageLimitContinuationOfRunId` (`limit.rs`).
- `talia-kernel`: `ImportedWork::imported_at`; `talia-import` implements it.
- `talia-kernel`: `ThreadTasks::next_run_in`; `talia-schedules` implements it.
- `talia-kernel`: `FirstSweep`; `talia-import` waits for it. `talia-engine`: no transcript for `thread.auto-settle`.
- `talia-kernel`, `talia-reads`: `Reads::records_as_stored`, which `Decide::records` uses: `thread.settle` asks for
  turn items, and that read converted the transcript.
- `talia-rules`: `resolve_idle_compaction`.
- `talia-server`: the feature, five tests, and `hit the limit` in the scripted `claude`.
