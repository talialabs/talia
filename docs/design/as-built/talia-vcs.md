# talia-vcs (T29)

## What exists

- `subscribeVcsStatus`, `subscribeVcsBranch`, `vcs.refreshStatus`, `vcs.refreshBranch`; the kernel's `VcsStatusRefresh` for `talia-checkpoints`: the local part, and after a run the remote part with the branch's pull request, asked again where there was none.
- A followed folder's git folder is watched (`broadcaster/head.rs`, `watch.rs`). One deleted and made again, or any loss of events by the system, has it looked at and watched anew. A git folder that is made again only after its removal was looked at is not noticed until somebody follows the folder again, as upstream. A full refresh that panics fails for those who asked and leaves the next one free to run.
- `worktree_base.rs`: every worktree with a new branch and a base is made through here (`GitManager.createWorktree`): in a repository on GitHub the base is also written as `branch.<name>.gh-merge-base`, where `gh pr create` looks. Missing: upstream also asks the hosts about a remote that no host name places (a GitHub Enterprise host that does not say so), here and after a push.
- `vcs.listRefs`, `switchRef`, `createRef`, `init`, `pull`, `createWorktree`, `removeWorktree`; `workspace.listFolders`, `workspace.scanFolders` (`scan.rs`; `tests/upstream/scan.sh` records upstream's answers for 14 folders). `every_project_folder` is the list for a move to another machine: without the limit, and an error where the scan could not look; `tests/upstream/project-folders.sh` records `discoverFolders` and `projectFolders` for 9 projects.
- A worktree's threads follow its branch (`broadcaster/sync.rs`, upstream's `WorktreeBranchSync.ts`): every branch a status read finds is recorded with `thread.metadata.update` on the threads of that folder. The cleanup does the same for a worktree it keeps because the branch moved (`storageCleanup.ts` `followBranch`). `tests/upstream/branch-sync.sh` records upstream's commands.
- `orchestration.getWorktreeThreadIds` (`places.rs`): the threads of a worktree, archived ones too, so that the app asks "Delete the worktree too?" with the last one.
- `auto_pull.rs`: upstream's `autoPullProjects`. Every project with "Pull automatically" is fetched and fast-forwarded at the start and at each fetch interval, open or not, with upstream's skips and pacing (`tests/upstream/auto-pull.sh` records upstream over 18 projects). Stricter than upstream, for the open folder too (`pull_holding`, `workflow.rs`): not while a run works in the checkout (looked at with the checkout's claim held), nor while a merge, rebase or `am` is unfinished, nor after a failed fetch; it is `git merge --ff-only --no-autostash --no-overwrite-ignore` of what was fetched, with a five-minute limit, not `git pull`. As upstream, a project folder inside a larger repository has that whole repository pulled. A followed folder is fetched again only while a client shows it (`shouldRunScopeWork`); the host's three pauses (locked, low power, battery) have nothing to act on, because upstream learns them from its desktop app (run as a web server it has none either).
- `launches.rs`: the kernel's `WorktreeLaunches` for `talia-launch`: `checkWorktreeBase`, and one attempt per launch (fetch, fallback base, branch, checkout, submodules, taking it back).
- `setup.rs`: upstream's `WorktreeSetupTracker` behind `subscribeWorktreeSetup`, `worktreeSetup.cancel` and the kernel's `WorkspaceHolds`. A finished setup is kept for 30 s.
- `scripts/`: upstream's `ProjectSetupScriptRunner`. The project's script (with the project's settings on top) is typed into a terminal of the thread through T33's `ScriptTerminals`, wrapped for bash, zsh, fish, nushell or PowerShell, and its end is read from a marker line with the exit code. A script that is not `async` fails the launch when it fails; an `async` one runs beside the agent. A cancel closes the terminal.
- `handoff.rs`, `tools.rs`: the kernel's `ThreadWorktrees` for the agents' `t3_worktree_handoff`, `_status` and `_list` (`WorktreeMcpService.ts`). The project's folder is only read, so uncommitted work stays in it; the worktree and branch are removed again if the thread cannot be moved. A dropped call (Stop) cancels a handoff as long as the thread was not moved: git ends, and the worktree and branch it made are removed again, as upstream's interrupt (it looks once more right before the move). From the move on it goes on, since moving the thread ends the session that made the call. A Stop that is only recorded (a mark on the resumed run) refuses the move too. A lost connection or a timeout at the client also cancels a move that has not bound yet; upstream binds once the worktree exists. Stricter than upstream, in taking back a move: a worktree (or task folder) that any thread is in stays, this one included, also when that cannot be read; and the branch goes only if this move made it and it is still at its start commit. A task folder that is taken back stays while another thread is in it, with or without a layout command. A project with repositories of its own moves the thread into a task folder with a worktree of every one, however many. `tests/upstream/handoff.sh` records upstream's service over 23 scripted repositories (dirty tree, conflict, taken branch or folder, failing hook, refused move, missing remote); `tests/it/handoff.rs` compares answers, the command and what is left on disk. As upstream: when `git worktree add` itself fails half way (a failing `post-checkout` hook), the worktree and branch it made stay.
- `restore.rs`: the kernel's `WorktreeRestore` for `talia-turn-start`, `talia-terminal` and `t3_thread_send` (`restoreMissingWorktree.ts`). A worktree that is gone, or holds only `node_modules` and `.next`, is made again at its path: from the local branch, else the pushed one, else a new branch from what the project has checked out. Only below the folders for worktrees, and below those of the server the data was imported from. The need for a setup is a file in `userdata/pending-worktree-setup` until a setup worked. A stop (the restore's caller going away) ends git and the hooks it runs; the checkout that is left is noted and the next restore fills its submodules. The folder of a task in several repositories gets back each checkout it lost, also while the thread's own folder is there, and a plain project folder its links (`restore_tasks.rs`); a checkout someone else made in such a place stops it, and so does a link or a folder with files and no `.git` (`git worktree repair` can bring that one back). Stricter than upstream: nothing is pruned from a repository unless git can then add the worktree, only `node_modules` and `.next` are emptied, and the restore of a task folder holds the lock that adding, renaming and removing hold. When something of a task folder is gone, the project's layout command (`worktreeLayout.create`) runs first, as in upstream: only the text a person approved, not for a thread over a link below full access, and one at a time per project. If it may not run or fails, plain checkouts come back (`tasks/layout.rs`, `lay_out_again`). Stricter than upstream: nor does it run while anything in the folder is saved nowhere else (`all_saved`, in doubt too), since a command that begins with `rm -rf "$T3_WORKTREE_ROOT"` would delete it. The folder that the restore itself makes for the command, still empty when it starts, is nobody's work; where that folder is a checkout (a project that is a repository) it is removed again, if empty, when the command did not end well, so that the next restore runs it. A folder that was there before, even empty, keeps the command away. A refused or failed command is in the log only, as in upstream; if files of it are then in the checkout's place, the restore fails and leaves them. What it started ends with it, also after a good end; a stop and the time limit send TERM, and KILL after a second. Git that gets a KILL leaves a checkout with a `.git`, some of its files, no index yet, and a `locked` or an `index.lock` beside its record. A checkout with an index is whole, also a locked one, and stays. So after a run that a signal, a stop or the limit ended, such a checkout is taken back from a place that was empty before it (or from the folder the restore made), with git's record of it, and made again. Only the files that its commit names go, one by one: with anything else there, or if git cannot list them, the folder stays and the restore fails and says why. A folder that git has no such record of stays too, whatever is in it. The same holds when a new task folder is laid out. A restore never takes a checkout for whole that has no index and git's lock of an unfinished one (a `locked` of `initializing` or the server's `t3-create-…`, or an `index.lock`; a person's own lock does not count): it fails, says how to remove it, and deletes nothing. Limit: a person's change to a file that git tracks, made in a half checkout during the run, cannot be told from what git cut short and goes with it. An undo does the same, and a stopped one ends the command with all it started. An ignored dependency that a package manager replaced with its own clone is dropped from the folder's record, unless a person tracks it by hand; the clone stays. Left out with the rest of managed policy: its `worktreeLayoutCommands`. Not done as upstream: a repository whose branch is made new, because the recorded one is gone, is not said.
- `half.rs`: a thread's plain worktree that git did not finish (the same test) is refused by the next message (also one sent by `t3_thread_send`), a terminal (`WorktreeRestore::unfinished`, asked before any shell starts, scripts' too) and an undo. Nothing is deleted or moved: the message gives the `git worktree remove -f -f` that does it, and the next message makes the worktree again from the branch. Where the folder is gone but git still has the record, git adds no other worktree there, so that is refused with the same command. A worktree this server is just making is waited for. A deliberate difference: upstream takes any folder with a `.git` for whole (`restoreMissingWorktree.ts`) and has no sweep at its start. A launch that was cut off never bound its worktree to the thread: it stays, unused, and the next message works in the project's folder. Limits: a sparse checkout killed between `worktree add --no-checkout` and the checkout has no lock and looks whole.
- Who may run it (`TaskFolders.ts`): nothing runs for a linked thread below full access, nor for an agent that lacks full access itself. For the latter the caller sets `WantedWorktree::asked_by` (and `run_setup_script(.., asked_by)`).
- `undo.rs`: the same for an undo, which also replaces a folder without its checkout, see `talia-checkpoints.md` and "Folders an undo sets aside" below. As upstream it runs no setup and does not make a deleted branch anew. In a task folder it makes every checkout that is gone again (`TaskFolders.restore`; `tests/upstream/tasks.sh` records upstream's), also when it takes only the conversation back; with something else in the place of one it fails and touches nothing there.
- `leases.rs`: who waits for whom in a folder (`workspaceLease.ts`), behind the kernel's `FolderLeases`. The order in which claims are taken is at the top of the file; keep to it. A turn's start holds every checkout of its project (`sharedCheckoutRoots`) or of its task folder (upstream: only the thread's own) until its run is stored as running, so a switch, pull or commit either comes first or sees the run and refuses. When the project cannot be read the start fails and is tried again. An undo holds every checkout of its task folder, so a switch, pull or commit in the other repositories waits for it; upstream holds only the thread's own folder, and a commit beside it can fall into the undo. The lock is not fair on purpose.
- `guard.rs`: a checkout keeps its branch while a run works in it (`sharedCheckoutGuard.ts`): also a run in a task folder that has it, and one in a project's folder into which the repository was just cloned.

## Task folders

`tasks/`: upstream's `TaskFolders.ts` for a project with several repositories, those found in its folder and those added. A worktree there is one folder with a checkout of each repository on the same branch, and links to what belongs to none. `workspace.taskFolder`, `addTaskFolderRepository`, `layoutCommands`, `approveLayoutCommands`, `vcs.createWorktree` and `removeWorktree` of the project's folder, a launch with several repositories (and of a plain folder that has some; past eight a launch takes none by default, a scheduled run all), the rename of a thread's branch in all of them, and the kernel's `ThreadFolders`: an agent is told about and granted the worktrees, never the checkouts they were made from, and also a tracked repository that was checked out in its place in the folder later. The checkouts of one folder run four at once, a repository after the one that holds it, and the progress counts the skipped ones. `talia-projects` lists the repositories it finds on the project (`syncFolders`), without which the web app offers no worktree.

**What the agent may write to besides its own folder** (`folders_of_thread`, `extra_roots`) is stricter than upstream (`forThread`, `forTaskFolder`), which resolves each folder and grants whatever that gives: an agent below full access could replace a folder with a link and be given the target in its next session. A folder reached through a link lying in the thread's folder, in its task folder or in another granted folder gives no root; it stays in the list. Judged in two passes, so that a folder that now leads to a large place (the home folder) does not count that place against folders a person linked there. A folder inside another granted one is not named: it is writable with it, and its name could become a link during the session. The folders left out as inside another are in `Workspace::nested_roots`, which only Codex gets: it protects `.git`, `.codex`, `.agents` and `.aws` at the top of each root it is named, and those of a nested repository would else be writable without asking. So Codex, as upstream, can still be given what such a name is swapped for during a session. Only the places of this thread count. Still followed: a folder that someone else who may write to its parent replaced, such as an agent of another project (in `~/mono`, say, where this one tracks `~/mono/shared`), and, unless the new link leads to a folder that contains it, a granted folder that its own agent replaced, which macOS sandboxes may allow. Others that resolve the same folders still follow such a link: checkpoints snapshot the repository it leads to (nothing is rewound there outside a task folder; in one, a checkout that leads elsewhere blocks the undo, except a link to another worktree of the same repository), a new task folder gets a worktree of it, and `pull_request_create` in a plain folder with one repository pushes from it. Discovery never lists a repository that a link leads out of the project, so only folders added by hand are concerned.

`thread_repositories.rs`: the kernel's `ThreadRepositories`, for the checkpoints: the tracked repositories of a thread and the submodules below them and its own folder (`WorkspaceFolders.forThread`, `submodules`), and what a rewind has to know of its task folder. `tests/upstream/repositories.sh` records upstream's answers.

`tests/upstream/tasks.sh` records upstream's service over ten scripted cases (a plain folder, a repository with others beside it, names that are taken, a failing hook, a layout command, undos); `tests/it/tasks.rs` compares answers, what is on disk and the branches. The walk has a step in both looks.

What deletes is in `tasks/remove.rs`. It never removes a folder recursively, and a removal a person asked for does not pass `force` to git: a checkout with work in it stays (the reasons above), as does anything somebody put beside the checkouts, and the message names what stayed. Upstream passes the app's `force` on. The one exception is upstream's `nestedGitlinksOnly`: when the project's repository holds a gitlink where a nested checkout was, git removes it only with force. Then it is forced, if each gitlink without its folder is one of a checkout this folder records, and only after the same look, which comes last; something staged of such a gitlink counts as a change. Such a checkout stays recorded until the checkout that holds it has gone.

- git follows a link, so before every removal, forced or not, the checkout must be no link and really lie in the task folder (`lies_in`).
- The project's own remove command cannot be told what to keep. It runs only when every checkout, asked by itself without the ones nested in it, loses nothing, and only links are beside them.
- Every wait is followed by a new look: who uses the folder after programs ended and after a command ran, the record after the folder's lock, and the command, its approval, who asks for it, the branches and the work when the command's turn comes.
- A launch that is taken back holds the folder's lock, reads the record again and stays if another thread works anywhere in the folder. If anything of the folder is kept, the launch says so and the thread keeps it.
- A creation or an added repository takes a branch back only when git said that this attempt made it and it still points where git started it. Stricter than upstream, which also deletes what an error before git was asked, or a cancel in the project's own checkout, finds under the name (another's branch), and a branch a hook has committed on. A folder that is given up also takes back the empty branch of a repository left out at an earlier level, which upstream keeps.
- What the project's layout command made is the exception: git cannot say who made it, so every branch of the name that was not there before the command ran goes, with its commits.
- Not covered: the look is at the commit, so an empty branch that a second creation of the same name made at the same commit can go with ours, when ours was gone already.
- Not covered: a cancel that lands while a `post-checkout` hook commits; `create_worktree` in `talia-git` then deletes the branch itself, with that commit.
- `vcs.createWorktree` and `removeWorktree` run a project command only for a session with `orchestration:operate` or `terminal:operate`.
- A creation that fails after the project's create command was started, and a launch or a handoff that is taken back, run the project's remove command first, for whoever asked, if it may still run and no other thread is in the folder, which is looked at again when the command has run. A stop of the server ends the wait for the command and the command; the folder then stays, recorded. Checkouts that are gone, deleted by the command or by anyone, are unregistered one by one: `git worktree prune` would also drop worktrees of the user's own that are only out of reach for now.
- A task's branch is renamed in one repository at a time, so two launches that picked one name get `x` and `x-2`.
- A scheduled run takes every repository, and a delegated child takes its parent's, or all when the default would take none (`childWorktreeRepositories`).

`tests/it/task_losses.rs` and `losses.rs` have a case for each; a new way to lose work gets one there.

## Proof

`tests/upstream/record.sh` runs upstream's services on generated repositories; 10 cases. More (`launch-*`) record upstream's whole server: a new worktree, failures, cancels, setup scripts and their retry, branch names and worktrees that are gone. `talia-server/tests/it/launches.rs` plays them on talia's server and compares answers, setup snapshots, stored events and files.

## Stricter than upstream

`vcs.removeWorktree` is what the app calls after a yes to that question, always with `force`. The question does not say what is lost, so `at_risk.rs` looks first and `force` is never passed on to git, which checks again as it removes. Whether something in it can be lost is one function, `what_would_be_lost_beside`, for this and for the storage cleanup: a new way to lose work goes there and into the list of `tests/it/losses.rs`, which runs against both. Refused, with the reason in the app's notice, is a worktree

- that the import lists or that is below the other server's home (`ImportedWork::has_folder`), by whatever link it was named;
- below T3 Code's folder for worktrees, also without an import (`neighbours.rs`): `worktrees` in `~/.t3` and `$T3CODE_HOME`, and the current and earlier folders its settings name. If those settings are there and cannot be read, every worktree outside talia's own folder stays;
- with changed or new files. Ignored files do not count and go with it, as upstream;
- with a submodule, also one inside another, that has something of its own: a change, a new or hidden file, a commit on no remote-tracking ref (a stash too), an unfinished merge or rebase, a locked index, worktrees of its own, files that an undo which did not work keeps in a `pre-rewind` ref (also for the cleanup of a deleted thread), or logs, branches, packs or folders of objects that cannot be read (git would take them for empty, or only warn; the loose objects are not opened one by one). The sentence names it. For the removal after the question, a commit that the main checkout's repository of the same submodule has under a ref that stays or `HEAD` does not count (a clone brings a tag that is on no branch; a shallow one has the recorded commit behind the branch), so one that the main checkout has only as a detached `HEAD` counts as kept, and none does while the worktree's repository of the submodule holds Git LFS content (a fetch brings only pointers); the cleanup is stricter there, as upstream. One with none of that goes with the worktree (talia initialises the submodules of every new worktree): the removal and the storage cleanup ask `what_would_be_lost_with_submodules`, and `talia-git` looks into the submodules again right before the folder goes. Upstream's button deletes it with its own work. Without `force`, which the app does not send, a checked-out submodule keeps the worktree, as upstream. The removal of a whole task folder is not this one: there a checkout with submodules stays, clean or not;
- with files in the folder of a submodule that was never checked out (git's status is silent about them), or such a folder that cannot be read;
- with an `index.lock`: a git command writes there, or was ended while it did;
- with a merge, rebase, cherry-pick or revert in progress, also between two picks: an autostash or the rest of a rebase is only in the worktree's git folder;
- with files marked `assume-unchanged` or `skip-worktree` whose changes `git status` hides. A name that is no UTF-8 counts as changed, for a submodule's folder too: git's output does not show it as it is on disk;
- with another repository or worktree anywhere in it, in ignored folders too, or a folder that cannot be looked into;
- on a detached `HEAD` with commits that no branch, remote branch or tag has, or with such commits left behind when a branch was checked out again: only the worktree's own log of `HEAD` names them. An amend twice in the middle of a rebase leaves one too. Commits of a branch are no reason, pushed or not: the branch stays;
- in which a program runs, whoever started it: agents of the other server, the user's shells, dev servers. It is found by its current folder (`/proc`; on a Mac `ps` and libproc, `talia-mac`) and has ten seconds to end, since the deleted thread's own agent is just being stopped. Projects and threads are looked at once more after that.

`/proc` hides the folder of some programs of the same user: those of a login session, and what runs under another group (`sg docker -c ...`), which agents start all the time. If every one of them kept a worktree, none would ever go. So such a program counts unless its closest parent that shows its folder works elsewhere, it is older than the worktree, or it is `systemd`, `gpg-agent` and the like (`SESSION_PROGRAMS`), or a part of an ssh session: what the root part started as the user, and its `sftp-server`; it always counts if a command on the way to that parent names the worktree. Not noticed: a hidden program that a parent elsewhere started straight in the worktree, and programs of other users, such as root's (`sudo` too) or a container's.

A Mac tells the folder of every process of the same user, so none of these rules is for it: one whose folder it does not tell keeps every folder. So does a list of processes that cannot be had (`ps` missing, failing or not done after 5 seconds).

Also lost, as upstream: the last name of commits that the worktree's `HEAD` reflog has from a rebase, a cherry-pick or a merge on a detached `HEAD`, or that only its `refs/worktree/*` have. git may delete them later.

The thread is deleted all the same, and the worktree stays for the user to look at.

These refusals go out as `EnvironmentAuthorizationError`, not as `GitCommandError`. The app prints "Could not remove <folder>. <message>" and cuts it off after four lines, and the message of a `GitCommandError` starts with the operation and the whole path, so the reason was not to be seen. It is the only other error the method may answer with, and the app only prints it. The refusals upstream has too (a project or a thread uses the folder) are as upstream sends them.

`cleanup.rs` is the kernel's `WorktreeCleanup` for `talia-storage`: it removes one worktree if nothing in it can be lost, and looks at everything twice. What it adds to the list above: it is only for folders really inside `<home>/worktrees`, or at `<repository>/<name>-<hash>`, as the server makes them, in a folder that the settings name or named (not one that T3 Code may use too); the branch must be the thread's; no lock; no mount in it; no project, task or other thread that uses it. Where no one can say what runs there (neither `/proc` nor a Mac), everything stays. The server's own refresh of a new worktree's index, a second after it was made, is waited for. It deletes no branch. As the removal after the question, it also removes a worktree with submodules, if they have nothing of their own. `cleanup/scratch.rs` does the same for the folder of a thread without a project, `<home>/scratch/<name>`: only an empty one, or one with nothing but `node_modules`. `cleanup/task.rs` looks at the folder of a task in several repositories, and `tasks/remove.rs` removes what it finds free. `restore.rs`, `vcs.removeWorktree` and the cleanup take the folder's lease, so that a worktree is not made again while it is being removed; the cleanup of a task folder takes that of the folder and of every checkout in it. Right before each checkout goes, after git's own checks, it is looked at once more whether the rules still want the folder gone, who uses any part of it, whether a program runs anywhere in it, and which files came; one who comes between two checkouts keeps the rest. The project's remove command is asked for the same, with every checkout in full, once its turn has come. A checkout that is not in its place any more stays registered: a person who moved it with `mv` can still run `git worktree repair` (upstream prunes it). If the server ends half-way, the record still lists what a checkout that is left holds; the next cleanup finishes it, or the thread's next turn makes only what is missing.

`cleanup/leftovers.rs` finishes a removal by a rule that ended half-way. Its record is written and synced as upstream's (`talia_settings::write_atomically`); one without a byte, which a power cut can leave, counts as no notes (upstream reports it in every sweep), and the folders set aside stay, listed as unused. Right before the folder moves, after every check, the removal is written to `storage-cleanup-leftovers.json` in the state folder (upstream's file and fields, and `mine` with more; notes without `mine` are left alone). It says which folder, which metadata (device, inode and birth, as text: `talia-json` rounds numbers as JavaScript does), `HEAD`, the index's time, and the exact name of the `<folder>.removing-<6 hex>` beside it. The note goes when the removal ends. `.git` is the last file to move there, the first to come back, and is deleted only when git has forgotten the worktree. So `.removing-*` has it only while all other files are there too or deleted, which tells the next sweep where the removal stopped:

- The folder is in its place, and `.removing-*` has some of its files: they are put back, all or none, unless a program runs in either. A rename that replaces nothing (`renameat2` on Linux, `renamex_np` on macOS; a file system without it is looked at first) keeps a file that comes meanwhile. The rules then look at the worktree anew.
- `.removing-*` has the worktree's `.git`: every file had passed the checks and was moved, so the rest is deleted, and git's metadata. Not if anybody worked there since: the metadata must be as noted, `git status` there may show nothing but deletions, no file may be newer than the folder (that finds ignored ones; without a birth time from the file system it stays), and no program, project or thread may use it. If git has made another worktree of that name by now, the files are compared with that one.
- Only `.git` is left in `.removing-*` (upstream's only case: git could not delete its metadata). The metadata goes, if it is the same folder with the same `HEAD` and index, not locked, and the `.git` in the folder's place, if there is one, is another's. Upstream looks only at the last. It is asked again when the files are gone. If git cannot answer, all stays.
- Anything else stays and is reported: some files in `.removing-*` and the folder not in its place (the user can have moved the rest), and a place that is not the server's any more.

Meanwhile nobody else has the folder; for a checkout of a task that is the whole task folder, as in its cleanup, because the next turn makes missing checkouts anew and git gives them the old name of the metadata.

A removal that a person asked for writes no note. If the server is killed during it, nothing deletes its `.removing-*`. `unused.rs` lists every such folder after an hour, in words that say what it is.

## Missing

- A message through `t3_thread_send` to a thread whose worktree cannot be made again is accepted and its run fails; upstream refuses the message.
- Setup scripts are compared with upstream in bash only; the wrapping for the other shells is written from its code and untested. After a script, a launch's or a restored worktree's, every instance that has read the worktree reads it again (`rescanWorkspace`, `ProviderSnapshots::rescan_workspace`); only a stand-in for the providers has seen `talia-vcs` call it.
- A folder that was kept at removal has no later way out: its thread is gone and nothing lists it.
- `threads.moveWorkspace`, `pr`.
- A turn's start whose policy names a folder outside the thread's own (`retryCheckout` in `ProviderTurnStartService.ts`) does not hold that folder. The session driver that upstream asks in `checkCompatible` is not asked.

## Surprises

- `ws.ts:3786` calls `checkWorktreeBase` for the web app's launches too: a taken branch or a missing base is refused before the thread exists.
- Git is cancelled through `GitDriver::with_cancel`, never by dropping the future: the driver cleans up after a cancel.
- `worktreeSetup.cancel` answers only when the attempt has cleaned up, as upstream's fiber interrupt does.
- `vcs.refreshBranch` answers before its read of the status ends. If `HEAD` moves meanwhile, that read can drop the cached remote part, and `refsRevision` is missing until the next poll. Upstream does the same, so a recorded case must not move `HEAD` after that call.
- Upstream runs the setup script for `existing_worktree` launches as well.

## Folders an undo sets aside

`.replaced-<worktree>-<random>/` beside the worktree (`undo.rs`). In it:

| Name | What |
|---|---|
| `folder` | what was in the way. It goes back, or what the new checkout lacks moves there and the rest is deleted once the files are back |
| `thread`, `request` | whose it is, and the undo that made it. All attempts of one undo have the same request |
| `superseded` | written before anything moves: the files of which the checkout had another version. A later merge leaves them out, so what an undo deleted since does not come back |
| `unsure` | written with it: something was left out that may be nowhere else |
| `merged` | nothing is left to move |
| `changed` | a new checkout that gave way, with anything in it that git did not put there, or before that is known. Never deleted |
| `checkout` | such a checkout in which nothing was written since git was asked. Deleted |
| `modules`, `modules-2`, … | the repositories of the submodules in `changed`, with their branches and stashes. The later ones are of a checkout that got the same record of git since |
| `record` | a link to git's record of the worktree, while our lock is on that |
| `kept` | the rest of `folder`. Never deleted |
| `told` | the request whose message named it, written before the message |
| `failed` | git's error, of a checkout made only in part that waits for the last attempt |

- `folder` becomes `kept` instead of being deleted when a file in it that git ignores
  differs from the worktree's, when there is `unsure`, or when there is `told` and a file
  is left in it: a person was told to look there, and may have worked in it. A `told`
  folder that is not merged yet becomes `kept` before the next merge, so nothing of it
  moves into the worktree, where the undo could delete it. It also becomes `kept` when a
  file is left that differs and is not in `superseded`, or has a ctime that is not older
  than that list: something that still runs in the folder wrote it after the merge. Below a
  listed folder that goes for each folder on the way too, since what is moved in keeps its
  own times. When a merge that was cut off goes on, its list keeps the time of the first
  one, and a path that the first one lacks gives `unsure`. A folder in which `told` cannot be
  written is not named while it still has a `folder`.
- A folder that cannot be read, on either side, is left out by itself; the rest arrives.
  A folder with a `.git` on both sides (a clone in `vendor/`) is one unit and stays whole.
- `.git` in a `changed` is renamed to `.git-was`, also in its submodules: it names git's
  record, which the worktree made next gets, and a commit would land there. Before that,
  what only the record has is saved, since the next prune deletes it: `modules` moves into
  the aside (copied if the repository is on another disk, without sockets and pipes), and if
  no branch is checked out the commit gets the ref `refs/talia/undo/<random>`. Nothing
  removes that ref: delete it with the folder (`git update-ref -d`). A ref of another commit
  and a `modules` with something else in it are never replaced: the next ones are called
  `<random>-2` and `modules-2`, and so on. Only if `modules` has all that is still in git's
  record is it a copy that was cut off, and then only the rest of the source is removed. After a kill in
  between, the next undo or start of a turn in that worktree, of any thread, does all this
  before it prunes, and fails with the reason if it cannot.
- Until that is done the record has git's `locked` file, so that no prune drops it, not
  even one for another thread's worktree or by a person. The file says that talia made it,
  and for which aside: only that aside removes it, or saves from a record it does not lead
  to. One without that part, of an earlier version, belongs to the only aside with a
  `record`, else to none. One that a person made stays, and then git makes no worktree
  there until they unlock it. Our lock never goes by itself when its aside is not found: a
  disk that is away, a folder that was moved and one that was deleted look the same. Git
  refuses the worktree then, and the message of the turn or undo says what happened, what
  to keep first and how to unlock it (`WorktreeLocked`).
- The record counts as the aside's if it names the worktree (also through a folder that is a
  link since), names `changed` (`git worktree repair`), or has the aside's lock, but not if
  another aside's lock is on it. Not told apart: a clone put exactly where the repository
  was, with a record of the same name for the same worktree and no lock. If `changed`
  was moved out, commits and `modules` are saved all the same. If it cannot be read, that is
  an error. If something at the worktree's path has a `.git` that does not say which record
  it uses (a folder, or not readable), nothing is saved and nothing is unlocked: lock,
  `record` and `changed/.git` stay for the next look.
- If the repository was moved, `record` leads nowhere. The record of the same name in the
  project's repository is taken if it has this aside's lock; a clone's has not. If there is
  none, `record` stays until the repository it belongs to is back, and nothing waits for it.
  An aside of a version before the lock has no `record`, and is not followed.
- Not saved: what else only the record names, which is the reflog, what was staged and then
  changed again, and the autostash and state of a rebase. The objects stay in the
  repository until git's gc removes them, by default after two weeks: `git fsck
  --lost-found` finds them. Moving the whole record into the aside would not change that,
  since gc looks only at records that are in the repository.
- For git in a submodule of a `changed`, from the aside:
  `git --git-dir=modules/<name> --work-tree=changed/<path> log`.
- A merge moves with a rename that replaces nothing (`RENAME_NOREPLACE`, else a hard link),
  because the agent is open by then. What it made meanwhile stays, and so does the aside's.
- The last look at a clean checkout, after it was moved, compares names, sizes and times and
  does not ask git: a submodule names the place where it was.
- A message names three folders. Only these are `told`; those that no message has named
  come first.
- An attempt that will be repeated leaves its checkout in place if anything is in it, and
  the next one goes on with it, so an undo leaves one `changed`, not five with a
  `node_modules` each. If git made the checkout only in part (a hook failed), the
  attempts after it give the same error without trying again; a new undo does try.
- Known limit: a program that still runs in the old folder after the merge, such as an editor
  or a dev server, writes into `folder`. Its edit of a file that the checkout has too is
  noticed only by the times of the file, and `folder` is then kept. It is not noticed, and is
  deleted with `folder`, if the clock was set back since the merge, or if the program writes
  through a memory-mapped file, whose times the system can update later.
- Known limit: with a git older than 2.31, a project folder that is a link into a subfolder of
  its repository cannot have its worktree made again while a folder with `changed` that an undo
  set aside is beside it. Nothing is lost, and a newer git solves it.
- Not covered: folders that become unreadable or change while they are compared, and a
  clock that was set back between a merge and what is written after it.
