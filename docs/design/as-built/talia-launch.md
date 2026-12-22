# talia-launch (T23)

## What exists

- `orchestration.launchThread` for a thread in the project's own folder: new thread, repeated command id, reuse of an empty thread, with or without a first message.
- The first message's uploads are copied to the thread's ids and released again when the launch certainly stored no message.
- The preparation after the answer: record the folder's branch, then `prepared-run.release`. A failure sends `prepared-run.fail`, retried (1 s, doubling to 30 s) while the run is still preparing.
- A stop ends no run here. A preparation cut off by a kill or a stop leaves its run "preparing", and `talia-recovery` cancels it (at the stop, or at the next start), as upstream's `ProviderRuntimeRecoveryService` does; `ThreadLaunchService` has no recovery of its own. `talia-server/tests/it/first_turn.rs` shows both.
- The handlers of `prepared-run.release` and `prepared-run.fail`. `CheckpointScopes` and `PolicyResolver` are used when provided.

## Proof

`tests/launch.json`: 14 scenarios of upstream's `ThreadLaunchService`. The launcher must send the same commands, give the same answers or errors and leave the same attachment files. `tests/prepared/`: 5 cases of upstream's orchestrator for the two handlers. `tests/upstream/regenerate.sh` writes both.

## Missing

- Both worktree strategies are refused (T29), with setup scripts, `prepared-run.progress` and `prepared-run.retry`.
- `CommandIntake` (the kernel names this crate): uploads on later messages, queued edits and question answers, the disabled-provider refusal on later messages. The engine dispatches commands as they are and refuses the ones with files.
- Scratch and managed folders; refusing a launch into a project that is still cloning.
- Text extraction from uploaded documents; redaction of secrets in a preparation's failure message.
- The answer's projection is built here from `Reads` (no port offers the client's form). Only command output is left out of it; upstream also shortens agent items, which shows only on a retry after the agent has worked.

## Surprises

- A message in the project folder also starts a run as "preparing": nothing runs until `prepared-run.release`.
- The preparation writes `thread.metadata.update` after the answer, even without a message.
- A reuse refused because the thread is not empty keeps the upload copies, as upstream does.
