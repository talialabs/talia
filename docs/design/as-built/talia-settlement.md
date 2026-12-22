# talia-settlement

What the server does by itself once threads go quiet (`orchestration-v2/ThreadSettlementService.ts`).

| File | |
|---|---|
| `rules.rs` | which thread settles, and with what time |
| `candidate.rs`, `sql/` | the threads a sweep reads, with upstream's statements |
| `sweep.rs`, `rechecks.rs`, `links.rs` | one sweep: settle, ask about pull requests, settle |
| `service.rs`, `foreground.rs` | when sweeps run; a delegated task that resumes brings its thread back |
| `command.rs` | `thread.auto-settle` |
| `scripts.rs` | the project's settle script once a thread with a worktree settles |

## Works

- Sweeps at start, every minute, on a change of its settings, after a merge, and for one thread when what held
  it open can have ended. Terminals with a running program keep a thread open.
- Pull requests are asked through `SettlementPullRequests` (`talia-pull-requests`).
- Settle scripts: one at a time, the last open thread of a shared worktree runs it, one that was not typed yet is
  typed after a restart. `talia-vcs` types it (`SettleScripts`). Never in a folder the server that was imported
  from uses (`ImportedWork::has_folder`).
- A new message unsettles a thread: `talia-cmd-message`.

## Proof

- `tests/upstream/`: upstream's service under Node on the worlds of `worlds.mjs`; `regenerate.sh`.
- `upstream/prove-first-minute <talia>`: 400 old threads in a home made by upstream's server, auto-settle after
  3 days, then `talia import`: both settle the same 71, with the same times. `talia-import/upstream/prove-settle`
  does the same for a small home after ten days.
- `upstream/prove-settle-script <talia>`: both servers run a project's script at the same steps.

## Missing

- `thread.auto-settle` does not look for a delegated thread that stopped at a usage limit, and nothing resumes
  a run when a limit ends (`UsageLimitRecoveryWorker.ts`, `usageLimitRecovery.ts`).
- Settle scripts do not keep their worktree from automatic cleanup: there is none yet.
- Threads of links (another machine's) do not exist, so nothing about them is checked beyond the fence
  `talia-vcs` applies to scripts.

## Surprises

- `talia-terminal` closes a settled thread's idle terminals in a reactor of its own, which can come after the
  script's terminal is open and its shell still idle. It leaves `settle-…` terminals alone.
- A script of the source that waited at the time of an import is dropped by the import.

## Changes outside the crate

- `talia-kernel`: `TerminalActivity::close_on_settle`, `SettleScripts`; `talia-terminal` and `talia-vcs`
  implement them.
- `talia-server`: the feature, two tests.
