# talia-vcs (T29), work in progress

## What exists

- `subscribeVcsStatus`, `subscribeVcsBranch`, `vcs.refreshStatus`, `vcs.refreshBranch`; the kernel's `VcsStatusRefresh` for `talia-checkpoints`.
- `vcs.listRefs`, `switchRef`, `createRef`, `init`, `pull`, `createWorktree`, `removeWorktree`; `workspace.listFolders`; `orchestration.getWorktreeThreadIds`.
- Proof: `tests/upstream/record.sh` runs upstream's services on generated repositories; 10 cases.

## Missing

- A launch into a new or existing worktree. `talia-launch` still refuses both. Only the git part is started: `talia-git/src/worktrees/base.rs` (`has_commit`, `has_ref_named`, `worktree_fallback_base`), without tests or callers.
- `subscribeWorktreeSetup`, `worktreeSetup.cancel`, `WorkspaceHolds`; `threads.moveWorkspace`.
- Setup scripts: upstream types them into a `TerminalManager` shell (`ProjectSetupScriptRunner.ts`), so they need a terminal crate.
- Task folders (projects of several repositories), `pr`, `branchChanges`, generated branch names.

## Plan for the launch (`ThreadLaunchService.ts` at the pin)

- Kernel port `WorktreeLaunches` (additive, `wants` in `talia-launch`, provided here): is the folder a repository, `check` (`checkWorktreeBase`, 498-625), `hold` (a guard; also answers `WorkspaceHolds`), `begin`, which gives one attempt: `create`, `cancel` / `is_cancelled`, `starting_agent` (no cancel after it), `finish`, `discard`. Dropping the attempt lets `worktreeSetup.cancel` answer.
- Here: the tracker (`WorktreeSetupTracker.ts`) as one `tokio::sync::watch` per thread, 30 s retention through `Env.clock`; the git steps (839-1048) with `GitDriver::with_cancel`, never by dropping the future, because the driver cleans up after a cancel; `discard` keeps a worktree that `threads_in` finds other threads in.
- `talia-launch`: `resolveClientWorkspaceStrategy` (2024-2074), then `check`, both before the thread exists; strategies `Existing` and `Worktree` instead of `Bound`; a retry takes the strategy of the accepted run (`workspacePreparation`, 1795-1898), and an empty launch without a worktree prepares again under `<cmd>:resume:<uuid>`; handler of `prepared-run.progress` (`Orchestrator.ts:14890`); order in the background `:progress:worktree`, `:workspace`, `:progress:setup`, `:release`, and `:cancel-workspace` after a removal; an interrupted or cancelled run cancels the attempt (`EventSink::subscribe`).
- Proof: worktree scenarios in `talia-launch/tests/upstream/scenarios.mjs`; its harness already runs upstream's real git and tracker, so it can record the snapshots too. The fake there must hold back `:progress:*`.

## Surprises

- `ws.ts:3786` calls `checkWorktreeBase` for the web app's launches too, not only for agents: a taken branch or a missing base is refused before the thread exists.
- A launch without a message whose worktree fails must block the thread's next message (`workspaceFailure`, `Orchestrator.ts:4212`), or it runs in the project's own checkout. `talia-cmd-message` knows only `is_held`.
- Upstream runs the setup script for `existing_worktree` launches as well.
