# talia-vcs (T29)

## What exists

- `subscribeVcsStatus`, `subscribeVcsBranch`, `vcs.refreshStatus`, `vcs.refreshBranch`; the kernel's `VcsStatusRefresh` for `talia-checkpoints`: the local part, and after a run the remote part with the branch's pull request, asked again where there was none.
- `vcs.listRefs`, `switchRef`, `createRef`, `init`, `pull`, `createWorktree`, `removeWorktree`; `workspace.listFolders`, `workspace.scanFolders` (`scan.rs`; `tests/upstream/scan.sh` records upstream's answers for 14 folders).
- A worktree's threads follow its branch (`broadcaster/sync.rs`, upstream's `WorktreeBranchSync.ts`): every branch a status read finds is recorded with `thread.metadata.update` on the threads of that folder. The cleanup does the same for a worktree it keeps because the branch moved (`storageCleanup.ts` `followBranch`). `tests/upstream/branch-sync.sh` records upstream's commands.
- `orchestration.getWorktreeThreadIds` (`places.rs`): the threads of a worktree, archived ones too, so that the app asks "Delete the worktree too?" with the last one.
- `launches.rs`: the kernel's `WorktreeLaunches` for `talia-launch`: `checkWorktreeBase`, and one attempt per launch (fetch, fallback base, branch, checkout, submodules, taking it back).
- `setup.rs`: upstream's `WorktreeSetupTracker` behind `subscribeWorktreeSetup`, `worktreeSetup.cancel` and the kernel's `WorkspaceHolds`. A finished setup is kept for 30 s.
- `scripts/`: upstream's `ProjectSetupScriptRunner`. The project's script (with the project's settings on top) is typed into a terminal of the thread through T33's `ScriptTerminals`, wrapped for bash, zsh, fish, nushell or PowerShell, and its end is read from a marker line with the exit code. A script that is not `async` fails the launch when it fails; an `async` one runs beside the agent. A cancel closes the terminal.
- `handoff.rs`, `tools.rs`: the kernel's `ThreadWorktrees` for the agents' `t3_worktree_handoff`, `_status` and `_list` (`WorktreeMcpService.ts`). The project's folder is only read, so uncommitted work stays in it; the worktree and branch are removed again if the thread cannot be moved. A handoff goes on when the call is dropped, since moving the thread ends the session that made it. A project with repositories of its own moves the thread into a task folder with a worktree of every one, however many. `tests/upstream/handoff.sh` records upstream's service over 23 scripted repositories (dirty tree, conflict, taken branch or folder, failing hook, refused move, missing remote); `tests/it/handoff.rs` compares answers, the command and what is left on disk. As upstream: when `git worktree add` itself fails half way (a failing `post-checkout` hook), the worktree and branch it made stay.
- `restore.rs`: the kernel's `WorktreeRestore` for `talia-turn-start`, `talia-terminal` and `t3_thread_send` (`restoreMissingWorktree.ts`). A worktree that is gone, or holds only `node_modules` and `.next`, is made again at its path: from the local branch, else the pushed one, else a new branch from what the project has checked out. Only below the folders for worktrees, and below those of the server the data was imported from. The need for a setup is a file in `userdata/pending-worktree-setup` until a setup worked. A stop (the restore's caller going away) ends git and the hooks it runs; the checkout that is left is noted and the next restore fills its submodules. The folder of a task in several repositories gets back each checkout it lost, also while the thread's own folder is there, and a plain project folder its links (`restore_tasks.rs`); a checkout someone else made in such a place stops it, and so does a link or a folder with files and no `.git` (`git worktree repair` can bring that one back). Stricter than upstream: nothing is pruned from a repository unless git can then add the worktree, only `node_modules` and `.next` are emptied, and the restore of a task folder holds the lock that adding, renaming and removing hold. Not done as upstream: the project's layout command does not run again, and an ignored dependency that a package manager replaced with its own clone stops the restore instead of being dropped from the record; a repository whose branch is made new, because the recorded one is gone, is not said.
- Who may run it (`TaskFolders.ts`): nothing runs for a linked thread below full access, nor for an agent that lacks full access itself. For the latter the caller sets `WantedWorktree::asked_by` (and `run_setup_script(.., asked_by)`).
- `undo.rs`: the same for an undo, which also replaces a folder without its checkout, see `talia-checkpoints.md`. As upstream it runs no setup and does not make a deleted branch anew. In a task folder it makes every checkout that is gone again (`TaskFolders.restore`; `tests/upstream/tasks.sh` records upstream's), also when it takes only the conversation back; with something else in the place of one it fails and touches nothing there. Not there yet: the project's layout command, which upstream runs first.
- `leases.rs`: who waits for whom in a folder (`workspaceLease.ts`), behind the kernel's `FolderLeases`. The order in which claims are taken is at the top of the file; keep to it. A turn's start holds every checkout of its project (`sharedCheckoutRoots`) or of its task folder (upstream: only the thread's own) until its run is stored as running, so a switch, pull or commit either comes first or sees the run and refuses. When the project cannot be read the start fails and is tried again. An undo holds every checkout of its task folder, so a switch, pull or commit in the other repositories waits for it; upstream holds only the thread's own folder, and a commit beside it can fall into the undo. The lock is not fair on purpose.
- `guard.rs`: a checkout keeps its branch while a run works in it (`sharedCheckoutGuard.ts`): also a run in a task folder that has it, and one in a project's folder into which the repository was just cloned.

## Task folders

`tasks/`: upstream's `TaskFolders.ts` for a project with several repositories, those found in its folder and those added. A worktree there is one folder with a checkout of each repository on the same branch, and links to what belongs to none. `workspace.taskFolder`, `addTaskFolderRepository`, `layoutCommands`, `approveLayoutCommands`, `vcs.createWorktree` and `removeWorktree` of the project's folder, a launch with several repositories (and of a plain folder that has some; past eight a launch takes none by default, a scheduled run all), the rename of a thread's branch in all of them, and the kernel's `ThreadFolders`: an agent is told about and granted the worktrees, never the checkouts they were made from, and also a tracked repository that was checked out in its place in the folder later. The checkouts of one folder run four at once, a repository after the one that holds it, and the progress counts the skipped ones. `talia-projects` lists the repositories it finds on the project (`syncFolders`), without which the web app offers no worktree.

`thread_repositories.rs`: the kernel's `ThreadRepositories`, for the checkpoints: the tracked repositories of a thread and the submodules below them and its own folder (`WorkspaceFolders.forThread`, `submodules`), and what a rewind has to know of its task folder. `tests/upstream/repositories.sh` records upstream's answers.

`tests/upstream/tasks.sh` records upstream's service over six scripted cases (a plain folder, a repository with others beside it, names that are taken, a failing hook, a layout command); `tests/it/tasks.rs` compares answers, what is on disk and the branches. The walk has a step in both looks.

What deletes is in `tasks/remove.rs`. It never removes a folder recursively, and a removal a person asked for does not pass `force` to git: a checkout with work in it stays (the reasons above), as does anything somebody put beside the checkouts, and the message names what stayed. Upstream passes the app's `force` on. The one exception is upstream's `nestedGitlinksOnly`: when the project's repository holds a gitlink where a nested checkout was, git removes it only with force. Then it is forced, if each gitlink without its folder is one of a checkout this folder records, and only after the same look, which comes last; something staged of such a gitlink counts as a change. Such a checkout stays recorded until the checkout that holds it has gone.

- git follows a link, so before every removal, forced or not, the checkout must be no link and really lie in the task folder (`lies_in`).
- The project's own remove command cannot be told what to keep. It runs only when every checkout, asked by itself without the ones nested in it, loses nothing, and only links are beside them.
- Every wait is followed by a new look: who uses the folder after programs ended and after a command ran, the record after the folder's lock, and the command, its approval, who asks for it, the branches and the work when the command's turn comes.
- A launch that is taken back holds the folder's lock, reads the record again and stays if another thread works anywhere in the folder.
- `vcs.createWorktree` and `removeWorktree` run a project command only for a session with `orchestration:operate` or `terminal:operate`.
- A creation that fails after the project's create command was started, and a launch or a handoff that is taken back, run the project's remove command first, for whoever asked, if it may still run and no other thread is in the folder, which is looked at again when the command has run. A stop of the server ends the wait for the command and the command; the folder then stays, recorded. Checkouts that are gone, deleted by the command or by anyone, are unregistered one by one: `git worktree prune` would also drop worktrees of the user's own that are only out of reach for now.
- A task's branch is renamed in one repository at a time, so two launches that picked one name get `x` and `x-2`.
- A scheduled run takes every repository, and a delegated child takes its parent's, or all when the default would take none (`childWorktreeRepositories`).

`tests/it/task_losses.rs` and `losses.rs` have a case for each; a new way to lose work gets one there.

## Proof

`tests/upstream/record.sh` runs upstream's services on generated repositories; 10 cases. Eight more (`launch-*`) record upstream's whole server: a new worktree, failures, cancels, setup scripts, branch names and worktrees that are gone. `talia-server/tests/it/launches.rs` plays them on talia's server and compares answers, setup snapshots, stored events and files.

## Stricter than upstream

`vcs.removeWorktree` is what the app calls after a yes to that question, always with `force`. The question does not say what is lost, so `at_risk.rs` looks first and `force` is never passed on to git, which checks again as it removes. Whether something in it can be lost is one function, `what_would_be_lost`, for this and for the storage cleanup: a new way to lose work goes there and into the list of `tests/it/losses.rs`, which runs against both. Refused, with the reason in the app's notice, is a worktree

- that the import lists or that is below the other server's home (`ImportedWork::has_folder`), by whatever link it was named;
- below T3 Code's folder for worktrees, also without an import (`neighbours.rs`): `worktrees` in `~/.t3` and `$T3CODE_HOME`, and the current and earlier folders its settings name. If those settings are there and cannot be read, every worktree outside talia's own folder stays;
- with changed or new files, or a submodule that is checked out. Ignored files do not count and go with it, as upstream;
- with files in the folder of a submodule that was never checked out (git's status is silent about them), or such a folder that cannot be read;
- with an `index.lock`: a git command writes there, or was ended while it did;
- with a merge, rebase, cherry-pick or revert in progress: an autostash or the rest of a rebase is only in the worktree's git folder;
- with files marked `assume-unchanged` or `skip-worktree` whose changes `git status` hides. A name that is no UTF-8 counts as changed, for a submodule's folder too: git's output does not show it as it is on disk;
- with another repository or worktree anywhere in it, in ignored folders too, or a folder that cannot be looked into;
- on a detached `HEAD` with commits that no branch, remote branch or tag has. Commits of a branch are no reason, pushed or not: the branch stays;
- in which a program runs, whoever started it: agents of the other server, the user's shells, dev servers. It is found by its current folder in `/proc` (Linux only) and has ten seconds to end, since the deleted thread's own agent is just being stopped. Projects and threads are looked at once more after that.

`/proc` hides the folder of some programs of the same user: those of a login session, and what runs under another group (`sg docker -c ...`), which agents start all the time. If every one of them kept a worktree, none would ever go. So such a program counts unless its closest parent that shows its folder works elsewhere, it is older than the worktree, or it is `systemd`, `gpg-agent` and the like (`SESSION_PROGRAMS`), or a part of an ssh session: what the root part started as the user, and its `sftp-server`; it always counts if a command on the way to that parent names the worktree. Not noticed: a hidden program that a parent elsewhere started straight in the worktree, and programs of other users, such as root's or a container's.

Also lost, as upstream: the last name of commits that only the worktree's `HEAD` reflog or its `refs/worktree/*` have, such as those before a `reset --hard`. git may delete them later.

The thread is deleted all the same, and the worktree stays for the user to look at.

These refusals go out as `EnvironmentAuthorizationError`, not as `GitCommandError`. The app prints "Could not remove <folder>. <message>" and cuts it off after four lines, and the message of a `GitCommandError` starts with the operation and the whole path, so the reason was not to be seen. It is the only other error the method may answer with, and the app only prints it. The refusals upstream has too (a project or a thread uses the folder) are as upstream sends them.

`cleanup.rs` is the kernel's `WorktreeCleanup` for `talia-storage`: it removes one worktree if nothing in it can be lost, and looks at everything twice. What it adds to the list above: it is only for folders really inside `<home>/worktrees`, or at `<repository>/<name>-<hash>`, as the server makes them, in a folder that the settings name or named (not one that T3 Code may use too); the branch must be the thread's; no lock; no mount in it; no project, task or other thread that uses it. Without `/proc` everything stays. It deletes no branch. `cleanup/scratch.rs` does the same for the folder of a thread without a project, `<home>/scratch/<name>`: only an empty one, or one with nothing but `node_modules`. `restore.rs`, `vcs.removeWorktree` and the cleanup hold one lock per folder, so that a worktree is not made again while it is being removed.

## Missing

- A message through `t3_thread_send` to a thread whose worktree cannot be made again is accepted and its run fails; upstream refuses the message.
- Setup scripts are compared with upstream in bash only; the wrapping for the other shells is written from its code and untested. After a script upstream also looks for new provider commands and skills in the worktree (`rescanWorkspace`); talia does not.
- Task folders: the storage cleanup leaves them alone.
- A folder that was kept at removal has no later way out: its thread is gone and nothing lists it.
- `threads.moveWorkspace`, `pr`.
- A turn's start whose policy names a folder outside the thread's own (`retryCheckout` in `ProviderTurnStartService.ts`) does not hold that folder. The session driver that upstream asks in `checkCompatible` is not asked.

## Surprises

- `ws.ts:3786` calls `checkWorktreeBase` for the web app's launches too: a taken branch or a missing base is refused before the thread exists.
- Git is cancelled through `GitDriver::with_cancel`, never by dropping the future: the driver cleans up after a cancel.
- `worktreeSetup.cancel` answers only when the attempt has cleaned up, as upstream's fiber interrupt does.
- `vcs.refreshBranch` answers before its read of the status ends. If `HEAD` moves meanwhile, that read can drop the cached remote part, and `refsRevision` is missing until the next poll. Upstream does the same, so a recorded case must not move `HEAD` after that call.
- Upstream runs the setup script for `existing_worktree` launches as well.
