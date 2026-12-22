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
- Folders below `worktrees/` that no thread ever had are reported and never removed, as upstream.

## What guards a deletion

A worktree goes only if a rule that is on says so and all of this holds, twice:

- it is really inside `<home>/worktrees`, links resolved; the import does not list it, nor is it below that server's home;
- no project, task or other thread uses it; its threads are idle, no session, setup or queued message;
- no terminal of any thread is open that was started in it, wherever its shell is now;
- no program has its current folder in it (`/proc`; on a system without it everything stays);
- it is a linked worktree on the thread's branch, not locked, with no merge, rebase, cherry-pick or revert going on;
- nothing changed or new, no file hidden from `git status`, no submodule (nor files in the folder of one that is not
  checked out), nested repository or mount; ignored files too if the user's rule keeps them, except whole
  `node_modules` folders. This is
  `what_would_be_lost` of `talia-vcs`, the same function that answers "Delete the worktree too?";
- on a detached `HEAD` it stays. Commits of the branch are no reason, pushed or not: the branch is never deleted.

`git worktree remove` then runs without `--force`. A file goes only if it is a regular file with one of those names, old
enough, in a folder that is no link and really inside the home, and the setting is still on when its turn comes.

## Differences from upstream

- Worktrees in a custom folder or one from an earlier setting are not cleaned ("Outside this server's own folder for
  worktrees"), nor are folders shared with the server that the data was imported from.
- "Keep when tracked files changed" also keeps new files, as "uncommitted changes" does.
- The programs, hidden files, nested repositories, mounts and unfinished merges above are talia's own reasons.
- A thread that stopped at a usage limit keeps its worktree for up to 8 days, or while its retry is planned.
- "Unchanged" compares with what was last fetched, by ancestry only: no fetch and no patch comparison, so more stays.
  A subagent's worktree does not count as merged through its parent's pull request.
- Not built: deleting checkpoint refs of deleted threads, scratch folders ("Thread has no branch"), task folders, git
  metadata left over by a failed removal, correcting a thread's stored branch, provider logs of deleted threads (talia
  writes none), and registered worktrees deeper inside a plain folder in the report of unused folders.

## Proof

`tests/it` runs the rules against real repositories. The walk step "worktrees that a rule cleans up" passes on talia in
both looks and on upstream's server (`--upstream`), so the page and the report's words are the same for it. There is
no recording of upstream's sweep: every other rule is compared with its code by reading only.

## Surprises

- The rules are in Settings → Worktrees, "Delete now" in Settings → Maintenance; there is no page called Storage.
- A thread counts as deleted before its agent has ended and the deletion's effects have run, and no event says when that
  is over. A sweep on the event alone came too early every time; hence the looks 2, 10 and 60 seconds later, which
  upstream does not need.
