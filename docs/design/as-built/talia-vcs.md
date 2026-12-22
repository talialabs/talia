# talia-vcs (T29)

## What exists

- `subscribeVcsStatus`, `subscribeVcsBranch`, `vcs.refreshStatus`, `vcs.refreshBranch`; the kernel's `VcsStatusRefresh` for `talia-checkpoints`.
- `vcs.listRefs`, `switchRef`, `createRef`, `init`, `pull`, `createWorktree`, `removeWorktree`; `workspace.listFolders`.
- `orchestration.getWorktreeThreadIds` (`places.rs`): the threads of a worktree, archived ones too, so that the app asks "Delete the worktree too?" with the last one.
- `launches.rs`: the kernel's `WorktreeLaunches` for `talia-launch`: `checkWorktreeBase`, and one attempt per launch (fetch, fallback base, branch, checkout, submodules, taking it back).
- `setup.rs`: upstream's `WorktreeSetupTracker` behind `subscribeWorktreeSetup`, `worktreeSetup.cancel` and the kernel's `WorkspaceHolds`. A finished setup is kept for 30 s.
- `scripts/`: upstream's `ProjectSetupScriptRunner`. The project's script (with the project's settings on top) is typed into a terminal of the thread through T33's `ScriptTerminals`, wrapped for bash, zsh, fish, nushell or PowerShell, and its end is read from a marker line with the exit code. A script that is not `async` fails the launch when it fails; an `async` one runs beside the agent. A cancel closes the terminal.
- `handoff.rs`, `tools.rs`: the kernel's `ThreadWorktrees` for the agents' `t3_worktree_handoff`, `_status` and `_list` (`WorktreeMcpService.ts`). The project's folder is only read, so uncommitted work stays in it; the worktree and branch are removed again if the thread cannot be moved. A handoff goes on when the call is dropped, since moving the thread ends the session that made it. Several repositories are refused. `tests/upstream/handoff.sh` records upstream's service over 23 scripted repositories (dirty tree, conflict, taken branch or folder, failing hook, refused move, missing remote); `tests/it/handoff.rs` compares answers, the command and what is left on disk. As upstream: when `git worktree add` itself fails half way (a failing `post-checkout` hook), the worktree and branch it made stay.
- `restore.rs`: the kernel's `WorktreeRestore` for `talia-turn-start` and `talia-terminal` (`restoreMissingWorktree.ts`). A worktree that is gone, or holds only `node_modules` and `.next`, is made again at its path: from the local branch, else the pushed one, else a new branch from what the project has checked out. Only below the folders for worktrees, and below those of the server the data was imported from. The need for a setup is a file in `userdata/pending-worktree-setup` until a setup worked.
- Who may run it (`TaskFolders.ts`): nothing runs for a linked thread below full access, nor for an agent that lacks full access itself. For the latter the caller sets `WantedWorktree::asked_by` (and `run_setup_script(.., asked_by)`).

## Proof

`tests/upstream/record.sh` runs upstream's services on generated repositories; 10 cases. Eight more (`launch-*`) record upstream's whole server: a new worktree, failures, cancels, setup scripts, branch names and worktrees that are gone. `talia-server/tests/it/launches.rs` plays them on talia's server and compares answers, setup snapshots, stored events and files.

## Stricter than upstream

`vcs.removeWorktree` is what the app calls after a yes to that question, always with `force`. The question does not say what is lost, so `at_risk.rs` looks first and `force` is never passed on to git, which checks again as it removes. Refused, with the reason in the app's notice, is a worktree

- that the import lists or that is below the other server's home (`ImportedWork::has_folder`), by whatever link it was named;
- with changed or new files, or a submodule that is checked out. Ignored files do not count and go with it, as upstream;
- on a detached `HEAD` with commits that no branch, remote branch or tag has. Commits of a branch are no reason, pushed or not: the branch stays;
- in which a program runs, whoever started it: agents of the other server, the user's shells, dev servers. It is found by its current folder in `/proc` (Linux only) and has ten seconds to end, since the deleted thread's own agent is just being stopped.

The thread is deleted all the same, and the worktree stays for the user to look at.

## Missing

- A message through `t3_thread_send` to a thread whose worktree cannot be made again is accepted and its run fails; upstream refuses the message. A missing task folder is not made again.
- Setup scripts are compared with upstream in bash only; the wrapping for the other shells is written from its code and untested. After a script upstream also looks for new provider commands and skills in the worktree (`rescanWorkspace`); talia does not.
- Task folders (projects of several repositories): a launch into one is refused. `threads.moveWorkspace`, `pr`, `branchChanges`.

## Surprises

- `ws.ts:3786` calls `checkWorktreeBase` for the web app's launches too: a taken branch or a missing base is refused before the thread exists.
- Git is cancelled through `GitDriver::with_cancel`, never by dropping the future: the driver cleans up after a cancel.
- `worktreeSetup.cancel` answers only when the attempt has cleaned up, as upstream's fiber interrupt does.
- `vcs.refreshBranch` answers before its read of the status ends. If `HEAD` moves meanwhile, that read can drop the cached remote part, and `refsRevision` is missing until the next poll. Upstream does the same, so a recorded case must not move `HEAD` after that call.
- Upstream runs the setup script for `existing_worktree` launches as well.
