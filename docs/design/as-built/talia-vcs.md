# talia-vcs (T29)

## What exists

- `subscribeVcsStatus`, `subscribeVcsBranch`, `vcs.refreshStatus`, `vcs.refreshBranch`; the kernel's `VcsStatusRefresh` for `talia-checkpoints`.
- `vcs.listRefs`, `switchRef`, `createRef`, `init`, `pull`, `createWorktree`, `removeWorktree`; `workspace.listFolders`.
- `launches.rs`: the kernel's `WorktreeLaunches` for `talia-launch`: `checkWorktreeBase`, and one attempt per launch (fetch, fallback base, branch, checkout, submodules, taking it back).
- `setup.rs`: upstream's `WorktreeSetupTracker` behind `subscribeWorktreeSetup`, `worktreeSetup.cancel` and the kernel's `WorkspaceHolds`. A finished setup is kept for 30 s.

## Proof

`tests/upstream/record.sh` runs upstream's services on generated repositories; 10 cases. The launch and the setup are not among them: they are only tested through the server (`talia-server/tests/it/first_turn/worktree.rs`).

## Missing

- Setup scripts, which upstream types into a terminal (`ProjectSetupScriptRunner.ts`): shown as skipped.
- Task folders (projects of several repositories): a launch into one is refused. `threads.moveWorkspace`, `pr`, `branchChanges`, generated branch names.

## Surprises

- `ws.ts:3786` calls `checkWorktreeBase` for the web app's launches too: a taken branch or a missing base is refused before the thread exists.
- Git is cancelled through `GitDriver::with_cancel`, never by dropping the future: the driver cleans up after a cancel.
- `worktreeSetup.cancel` answers only when the attempt has cleaned up, as upstream's fiber interrupt does.
- `vcs.refreshBranch` answers before its read of the status ends. If `HEAD` moves meanwhile, that read can drop the cached remote part, and `refsRevision` is missing until the next poll. Upstream does the same, so a recorded case must not move `HEAD` after that call.
- Long texts are cut at a character; upstream cuts at a grapheme.
- Upstream runs the setup script for `existing_worktree` launches as well.
