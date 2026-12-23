# talia-storage

The storage cleanup, upstream's `storageCleanup.ts`: worktrees, saved browser files and rotated logs go by the
user's rules. It deletes only this server's own things, and all rules are off until the user turns one on.

## What exists

- `server.getStorageCleanupReport` (a stream: `null` or the last report, then each new one) and
  `server.runStorageCleanup`, with the capabilities that let the app show the rules (Settings → Worktrees) and "Delete
  now" and "Last run" (Settings → Maintenance).
- `service.rs`: a sweep at the start, every hour, when a rule changes, when a thread was deleted, when the session ends
  that a deleted thread's worktree waited for, 2, 10 and 60 seconds later if it still waits, and when asked. One at a time; a stop waits for the worktree it is at.
- `rules.rs`, `threads.rs`: the rules of the project, else the server's; when a thread is idle; its last activity;
  which thread a worktree belongs to.
- `worktrees.rs`: which worktrees are due, and the report's reasons in upstream's words. The removal is `cleanup.rs` of
  `talia-vcs` behind the kernel's `WorktreeCleanup`; it asks here once more (`kept_since`) right before.
- `files.rs`: files straight in `userdata/browser-artifacts`, and `*.log.N` and `*.ndjson.N` below `userdata/logs`,
  which includes the older parts of `talia.log`.
- `logs.rs`: the current provider log of a deleted thread (`logs/provider/events.<thread>.log`) goes under the rule for
  logs, once it is as old as the rule says. Only a thread's row that says it is deleted makes it go, never a row that is
  missing; a file name that a live thread has too stays; and it is looked at again with the locks of its threads held,
  parents first. A dry run counts the same files.
- `snapshots.rs`: the undo snapshots of deleted threads, git refs and their rows, in every sweep and under no rule, as
  upstream. What keeps one is listed at its top with upstream's lines. It is not in the report, only in the log.
- `TALIA_CLEANUP_DRY_RUN=1`: nothing of all this is deleted; the log and the report ("Would be removed: ...")
  say what would be, and why. The log names the repository and each ref (`undo snapshots go`), and the folder
  (`would remove a folder nobody needs`); a real run logs the same.

## What guards a deletion

A worktree goes only if a rule that is on says so and all of this holds, twice:

- it is really inside `<home>/worktrees`, or exactly at `<folder>/<repository>/<name>-<hash>` in a folder that the settings name
  or named before (none of these from a home inside a git worktree, whose settings are a copy), links resolved; the
  import does not list it, nor is it below that server's home, nor, for a named folder, may T3 Code have it too;
- no project, task or other thread uses it; its threads are idle, no session, setup or queued message;
- no terminal of any thread is open that was started in it, wherever its shell is now;
- no program has its current folder in it (`/proc`, on a Mac `talia-mac`; where neither is, everything stays);
- it is a linked worktree on the thread's branch, not locked, with no merge, rebase, cherry-pick or revert going on;
- nothing changed or new, no file hidden from `git status`, no nested repository or mount, no files in the folder of a
  submodule that is not checked out; ignored files too if the user's rule keeps them, except whole `node_modules`
  folders;
- its submodules, also those inside others, have nothing of their own either: the same for their files, and every commit
  of their repositories (branches, tags, stashes, the reflog; also of one that is no longer checked out) is on a
  remote-tracking ref, and they hold no files that an undo still keeps and no log or branch that cannot be read. Those
  repositories lie in git's folder for the worktree and go with it (`submodule_work.rs` of
  `talia-git`); a restored worktree clones them again. "Delete the worktree too?" asks this point and the one above with
  the same function (`what_would_be_lost_with_submodules` of `talia-vcs`), with ignored files never counted;
- on a detached `HEAD` it stays, and with commits that were made in it and that only its own log of `HEAD` still names.
  Commits of the branch are no reason, pushed or not: the branch and its log are never deleted.

A thread without a project has a folder directly in `<home>/scratch` instead, which no git knows. It goes by the rules
about time and deletion, never by those about commits, and only if it is empty or has nothing but `node_modules` without
a repository inside; a thread with a schedule that is on keeps it. The other points above hold for it too. The next turn
of the thread makes it again (`restore.rs` of `talia-vcs`), empty.

The folder of a task in several repositories goes checkout by checkout (`cleanup/task.rs` of `talia-vcs` decides,
`tasks/remove.rs` deletes). Whoever uses any part of the folder keeps all of it; the points above then hold for each
checkout, and one that stays keeps those that hold it. Beside the checkouts only links go: another file keeps the folder.
By a rule about commits the project's own checkout must pass it, and the others must be merged or pushed; a folder whose
project is no repository then stays. The folder of a thread that is still there keeps its record, by which the next turn
makes all of it again; with a deleted thread the record goes, or shrinks to what stays. The project's command that takes
such folders apart runs only for a deleted thread, only when every checkout may go, and never for a thread that came
through a link. The report has one entry for each checkout.

An undo snapshot goes only if its thread is deleted, no live thread was forked from it (also through other forks), waits
to merge back from it or for its task, none of its effects waits or runs, and all of that still holds under the thread's
lock. Of an imported thread only the refs go that this server named: the others are the old server's too. Who reads them:
undo, the diffs of a thread and the capture of the next run, all by the thread's own scopes or those of a source it was
forked from by run. A recovery after a restart finds its captures as waiting effects. Events are not touched, so a client
that comes back reads the same.

`git worktree remove` then runs without `--force`, after talia has looked into the submodules once more. A file goes only if it is a regular file with one of those names, old
enough, in a folder that is no link and really inside the home, and the setting is still on when its turn comes.

## Differences from upstream

- Of a folder that the settings name upstream cleans worktrees at any depth and of any name, talia only where a server
  makes them and with a name as it gives, `-` and 16 hex digits at the end: one made by hand in `~/code` stays, with the
  files that git ignores. And none that T3 Code on this machine may use too. Folders shared with the server that the data
  was imported from stay.
- A home inside a git worktree is a copy for developing: its deleted threads may live in the original, so talia removes
  no undo snapshots from there. Upstream has that guard for worktrees only, and only for a worktree right around the
  home; talia looks at every folder above it.
- A folder with a `.git` in or above it in which git finds no repository keeps the undo snapshots of its threads, refs
  and rows; for upstream it has no repository, and the rows go.
- With `tracked-changes` ("Edited tracked files") upstream deletes a folder without a project with all its files; talia keeps it
  for any file, because nothing brings that back.
- `tracked-changes` also keeps new files, as "uncommitted changes" does.
- The programs, hidden files, nested repositories, mounts and unfinished merges above are talia's own reasons.
- A submodule with a merge or rebase that is not finished, or with worktrees of its own, keeps the worktree, and so do files
  in the folder of a submodule that is not checked out under every rule (upstream deletes them with `tracked-changes`).
- A clean worktree that tracks a bare-repository fixture (`HEAD`, `objects/`, `refs/`) stays, also after "Delete the
  worktree too?": it looks like a repository of its own. Upstream removes it. A person can remove it by hand.
- A worktree with more than 2,000,000 files and folders stays, as "could not be inspected"; upstream removes it. A person
  can remove it by hand.
- A worktree on a detached `HEAD` stays; upstream removes it when the commit is in a merged pull request.
- Of a task in several repositories: a checkout with submodules stays, clean or not, and one that is locked or on a detached
  `HEAD`. So does one on another branch than the thread's; with a deleted thread only the project's. The folder of a live
  thread stays if the project has a command that makes or removes such folders: a restore does not run it. A pull request that was merged counts
  only for the project's repository, not for the others.
- A worktree whose `.git` git-annex made a link stays, as "not a linked worktree"; upstream removes it. Who asks for its removal gets it.
- A thread that stopped at a usage limit keeps its worktree for up to 8 days, or while its retry is planned.
- Whether commits are elsewhere is asked as upstream does (`cleanup/shipped.rs` of `talia-vcs`): the default branch is
  fetched once per sweep and repository, commits also count under other names (a rebase, a cherry-pick), and a settled
  subagent's work counts when it is there or in the merged pull request of a thread it works for. The report names
  uncommitted changes where upstream already says "Not merged".
- An undo snapshot under a name that no capture gives stays, and the rows with it; upstream deletes the rows. So do the
  files that an undo keeps until one has worked (`pre-rewind`, `pre-rewind-<n>`, and `…-now`, which only a kill leaves):
  they may be nowhere else, and an undo can still work when its thread is deleted, which cancels its effect. Only an undo that failed
  leaves them, so they do not grow. Its mark `pre-rewind-done-*` and an `ordinal/<n>` that no record names go with the
  other snapshots of a deleted thread; upstream leaves the mark for good. Rows go only when a second listing, after the refs, finds none of their scope. The kept
  capture indexes (`t3-checkpoint-indexes`) of an older server are left: talia writes none.
- Undo snapshots inside submodules (a capture makes them, `talia-git`) go with their worktree, since the repositories do.
  The worktree of a thread that is still there stays if one of them has files that no pushed commit has: an undo passes
  over a submodule without its snapshot and says nothing. Upstream does not look. What an undo keeps until it has
  worked (`pre-rewind`, above) keeps the worktree also when its thread is deleted.
- As upstream, an annotated tag of the person's own in a submodule, on a pushed commit, goes with its text.
- A file that is only staged, in a submodule whose folder was then emptied by hand, goes: only the index had it.
- As upstream, a submodule's commit counts as pushed by the remote-tracking ref in the clone, also when the remote has
  deleted that branch since; nothing is fetched there.
- As upstream, a tag in a submodule that names no commit (a file, a folder) is not looked at and goes with it.
- As upstream, nobody looks whether another clone borrows a submodule's objects (`git clone --shared`); it breaks.
- Every sweep first finishes removals of earlier ones that ended half-way (`cleanup/leftovers.rs` of `talia-vcs`), also
  when all rules are off by now, as upstream does for git's metadata (`retryLeftovers`). Upstream does nothing about files
  that a killed removal had moved.
- Folders that no thread uses are reported as upstream does, in `<home>/worktrees`, in the folders that the settings name
  or named, and in `scratch`. Nothing removes them. What the server moved out of the way has texts
  of its own, also beside a worktree that lies deeper: `.removing-*` (a removal) and `.replaced-*` (an undo, `talia-checkpoints.md`) can
  have files that are nowhere else. Upstream reports its own (`.t3-replaced-*`) as any other folder.
- Not built: correcting a thread's stored branch.
- `events._global.log` never goes with a thread, also when a deleted thread's id can name no file of its own and upstream
  gives it that one.

## Proof

`tests/upstream/record.sh` runs upstream's cleanup of undo snapshots on 70 made-up threads and real refs;
`tests/it/snapshots.rs` compares every ref and row that is left. It also runs upstream's cleanup of worktrees and of folders
without a project on some 90 made-up ones, and by the rules about commits on 27 branches (landed by merge, rebase and
squash, pull requests, subagents) with a remote, without one and with one that does not answer, and on 42 worktrees with
submodules and 26 folders of tasks under each of the three rules about local files; `tests/it/folders.rs`
compares each reason and what is left, and names where talia keeps more. `tests/it/recorded.rs` cleans up a copy of a database and repository that upstream's server wrote (turns of
parity's scripted `claude`, a fork, three deletions): the dry run counts what goes, the real run removes just that, and what
is left is what upstream's own "Delete now" left. `tests/upstream/logs.mjs` runs upstream's cleanup on made-up threads and their logs, and `tests/it/logs.rs` compares which
files are left. `tests/it` runs the rules against real repositories. They
read the running programs from a folder of their own (`VcsFeature::with_processes`), or a hidden program on the
machine, such as a crash reporter, would keep what they expect to go; that the real `/proc` is read is tested in `talia-vcs`. The walk step "worktrees that a rule cleans up" passes on talia in
both looks and on upstream's server (`--upstream`), so the page and the report's words are the same for it. There is
no recording of upstream's sweep of worktrees: every other rule is compared with its code by reading only.

## Surprises

- The rules are in Settings → Worktrees, "Delete now" in Settings → Maintenance; there is no page called Storage.
- A thread counts as deleted before its agent has ended and the deletion's effects have run, and no event says when that
  is over. A sweep on the event alone came too early every time; hence the looks 2, 10 and 60 seconds later, which
  upstream does not need.
