# talia-launch (T23)

## What exists

- `orchestration.launchThread` for a thread in the project's own folder, in a new worktree or in an existing one: new thread, repeated command id, reuse of an empty thread, with or without a first message.
- The first message's uploads are copied to the thread's ids and released again when the launch certainly stored no message.
- The preparation after the answer: record the folder's branch, then `prepared-run.release`. A failure sends `prepared-run.fail`, retried (1 s, doubling to 30 s) while the run is still preparing.
- A stop ends no run here. A preparation cut off by a kill or a stop leaves its run "preparing", and `talia-recovery` cancels it (at the stop, or at the next start), as upstream's `ProviderRuntimeRecoveryService` does; `ThreadLaunchService` has no recovery of its own. `talia-server/tests/it/first_turn.rs` shows both.
- A new worktree: base and branch are checked before the thread exists (`strategy.rs`). Then, in the background, `:progress:worktree`, the worktree through the kernel's `WorktreeLaunches` (`talia-vcs`), `:workspace`, `:progress:setup`, `:release`. A user's cancel or a stop of the run cancels git and takes the worktree back; so does a server stop, which leaves the run to `talia-recovery`.
- When a launch without a message cannot make its worktree, `WorkspaceHolds::failure` keeps the reason and `talia-cmd-message` refuses the thread's next message.
- The handlers of `prepared-run.release`, `prepared-run.fail` and `prepared-run.progress`. `CheckpointScopes` and `PolicyResolver` are used when provided.
- The handler of `thread-title.generate` (`src/title/`), upstream's `ThreadTitleRegenerationService` with `TextGeneration` for Claude: the first title of a new thread and a regeneration, the prompt, the title-writing model (with project overrides, else `claude-haiku-5-5`), images, two retries and the 45 s limit. A title that cannot be written leaves the seed title; only a regeneration records the failure.

## Proof

`tests/launch.json`: 14 scenarios of upstream's `ThreadLaunchService`. The launcher must send the same commands, give the same answers or errors and leave the same attachment files. `tests/prepared/`: 5 cases of upstream's orchestrator for the two handlers. `tests/title.json` (prompt, conversation text, clean-up of the answer) and `tests/title-service.json` (19 situations of upstream's service: what it asks the model and which commands it sends). The `claude` command line is compared by running a fake script as `claude`. `tests/upstream/regenerate.sh` writes all of them. `first_turn.rs` in the server shows a title arriving.

## For a new worktree (T29): what this crate calls

Today it calls one git method, `talia_git::GitDriver::current_branch(cwd)`. It calls nothing of `talia-vcs` yet. It will `want` the kernel port `WorktreeLaunches` that `talia-vcs.md` on `feat/talia-vcs` plans, in this shape (line numbers are `ThreadLaunchService.ts`):

Before the thread exists, errors carrying upstream's messages:
- `is_repository(workspace_root)`: whether the project folder is one; a repository git cannot read is an error, which counts as "yes" (`resolveClientWorkspaceStrategy`, 2024-2074).
- `check(project id, title, workspace_root, base_ref, start_from_origin, branch: Option)`: `checkWorktreeBase` (498-625). Not called for a command id already accepted.

In the background, after the answer:
1. `hold(thread_id)`: a guard for as long as the preparation runs (also answers `WorkspaceHolds`).
2. `begin(thread_id)`: one attempt, with the tracker the web app watches.
3. this crate sends `prepared-run.progress` phase `worktree`.
4. `attempt.create(workspace_root, base_ref, start_from_origin, branch)` returns `{ path, branch }`. All of 800-1010 is inside it: the remote and the fetch, the fallback base when the recorded one is gone, flattening a temporary branch name that collides, `createWorktree`, its progress.
5. this crate records path and branch (`<cmd>:workspace`), runs the setup script (also for an existing worktree).
6. `rename_branch(path, old, new)` once a name is generated for a temporary branch (1095-1135).
7. `attempt.starting_agent()` before `prepared-run.release` (no cancel after it), then `attempt.finish(error: Option)`; `attempt.discard()` removes what was created when the launch fails, followed by `<cmd>:cancel-workspace`.

`attempt.is_cancelled()` / a cancelled future: the user's cancel, and an interrupted or cancelled run, stop the attempt.

For an existing worktree only `current_branch(path)` is needed.

## Missing

- Setup scripts are shown as skipped; the branch keeps its temporary name; projects of several repositories are refused; `prepared-run.retry`.
- The recorded scenarios have no worktree in them. One goes through the whole server (`talia-server/tests/it/first_turn/worktree.rs`), with two failures; cancel, retry and existing worktrees are untested.
- `CommandIntake` (the kernel names this crate): uploads on later messages, queued edits and question answers, the disabled-provider refusal on later messages. The engine dispatches commands as they are and refuses the ones with files.
- Scratch and managed folders; refusing a launch into a project that is still cloning.
- Text extraction from uploaded documents; redaction of secrets in a preparation's failure message.
- Titles from any provider but Claude: a thread set to another one gets `claudeAgent`'s small model, and none without an enabled Claude. No fallback for a Claude that is not installed, signed out or out of usage, no custom `textGenerators`, and no looking up of linked pull requests and issues for a title.
- The answer's projection is built here from `Reads` (no port offers the client's form). Only command output is left out of it; upstream also shortens agent items, which shows only on a retry after the agent has worked.

## Surprises

- A message in the project folder also starts a run as "preparing": nothing runs until `prepared-run.release`.
- The preparation writes `thread.metadata.update` after the answer, even without a message.
- A reuse refused because the thread is not empty keeps the upload copies, as upstream does.
- `launch.mjs` was not repeatable: the attachment ids are random. They are renumbered now.
