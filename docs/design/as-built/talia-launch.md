# talia-launch (T23)

## What exists

- `orchestration.launchThread` for a thread in the project's own folder, in a new worktree or in an existing one: new thread, repeated command id, reuse of an empty thread, with or without a first message.
- The first message's uploads are copied to the thread's ids and released again when the launch certainly stored no message.
- The preparation after the answer: record the folder's branch, then `prepared-run.release`. A failure sends `prepared-run.fail`, retried (1 s, doubling to 30 s) while the run is still preparing.
- A stop ends no run here. A preparation cut off by a kill or a stop leaves its run "preparing", and `talia-recovery` cancels it (at the stop, or at the next start), as upstream's `ProviderRuntimeRecoveryService` does; `ThreadLaunchService` has no recovery of its own. `talia-server/tests/it/first_turn.rs` shows both.
- A new worktree: base and branch are checked before the thread exists (`strategy.rs`). Then, in the background, `:progress:worktree`, the worktree through the kernel's `WorktreeLaunches` (`talia-vcs`), `:workspace`, `:progress:setup`, `:release`. A user's cancel or a stop of the run cancels git and takes the worktree back; so does a server stop, which leaves the run to `talia-recovery`.
- The project's setup script, for new and existing worktrees: before the release, or beside the agent when it is `async`. Running it is `talia-vcs`'s part; this crate says whose agent sent the run's message (`asked_by`), because an agent below full access gets no script.
- A retry after a preparation that had made the worktree sets it up again (`reusedWorktree`): followed as a new one's (script and agent only), messages wait, cancel and Stop end it, and the worktree stays.
- The branch's name (`names.rs`, `rename.rs`): a model is asked at the start of the preparation, beside the checkout and the setup script, for at most 20 s. The agent starts after the rename. All threads in the worktree are told. A name that fails leaves the old one and a notice in the thread.
- When a launch without a message cannot make its worktree, `WorkspaceHolds::failure` keeps the reason and `talia-cmd-message` refuses the thread's next message.
- The handlers of `prepared-run.release`, `prepared-run.fail`, `prepared-run.progress` and `prepared-run.retry`. `CheckpointScopes` and `PolicyResolver` are used when provided. After a retry the intake (`talia-web`) starts the preparation again through `RunPreparations`.
- The handler of `thread-title.generate` (`src/title/`), upstream's `ThreadTitleRegenerationService` with `TextGeneration` for Claude: the first title of a new thread and a regeneration, the prompt, the title-writing model (with project overrides, else `claude-haiku-5-5`), images, two retries and the 45 s limit. The model's id is the one the server's models (`talia_claude::ClaudeModels`) give it, also on Bedrock or Vertex. A title that cannot be written leaves the seed title; only a regeneration records the failure.
- A title is told what the message links (`title/links.rs`, `ThreadTitleLinks.ts`): the first two links that can be read, each with its title (300) and body (1200), or "unavailable" after 3 s. Who reads them is the kernel's `LinkSubjects` (`talia-pull-requests`: pull requests and issues of github.com and gitlab.com). `tests/title-links.json` holds upstream's answers.
- `SourceControlModel` (`src/texts.rs`): one question to the writer's model for the git menu, with the same CLI call. The prompts are `talia-git-actions`'s.
- Every answer for a title, a branch name or the git menu is checked against its schema where it is known who answered (`Writers::ask`), so that the error names that writer, as upstream's generators do. A model API's is checked by `talia-telemetry`.

## Proof

`tests/launch.json`: 14 scenarios of upstream's `ThreadLaunchService`. The launcher must send the same commands, give the same answers or errors and leave the same attachment files. `tests/prepared/`: 11 cases of upstream's orchestrator for the handlers of release, fail and retry; `parity/scenarios/61-retry-preparation.mjs` retries through the whole server. `tests/title.json` (prompt, conversation text, clean-up of the answer) and `tests/title-service.json` (19 situations of upstream's service: what it asks the model and which commands it sends). The `claude` command line is compared by running a fake script as `claude`. `tests/upstream/regenerate.sh` writes all of them. `first_turn.rs` in the server shows a title arriving.

The claims of uploads are `talia_web::claims`, shared with the intake of later commands.

## Missing

- Projects of several repositories are refused.
- `launch.json` has no worktree in it. Worktrees are proven through the whole server, against recordings of upstream's (`talia-server/tests/it/launches.rs`): new and existing worktrees, failures, cancels, setup scripts, branch names. A cancel while the model still looks for a name is not tested.
- Scratch and managed folders; refusing a launch into a project that is still cloning.
- Text extraction from uploaded documents.
- An instance that is off, not installed, signed out, used up or whose model writes no texts is replaced by another instance or model (`Situation::stand_in`, as `TextGeneration.ts`); for a review guide by one that can read a checkout (`guide_writer`). A selection that names a generator of `textGenerators` goes to its model API (`talia-telemetry`), with no stand-in for one that is off.
- The answer's projection is built here from `Reads` (no port offers the client's form). Only command output is left out of it; upstream also shortens agent items, which shows only on a retry after the agent has worked.

## Surprises

- A message in the project folder also starts a run as "preparing": nothing runs until `prepared-run.release`.
- The preparation writes `thread.metadata.update` after the answer, even without a message.
- A reuse refused because the thread is not empty keeps the upload copies, as upstream does.
- `launch.mjs` was not repeatable: the attachment ids are random. They are renumbered now.
