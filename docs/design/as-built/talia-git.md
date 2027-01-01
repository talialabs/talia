# talia-git, as built

Everything upstream's server does by running `git`, knowing nothing of threads
or RPC. Upstream pin: `scripts/upstream-pin.sh`.

## What exists

`GitDriver::new(GitSettings { env, ceiling, program }, ids)`. The environment
and the ids (a `talia_prims::UuidSource`) are injected. `with_cancel(token)` stops a handle's commands, each
with its whole process group.

| Part | Upstream | Entry points |
| --- | --- | --- |
| Runners | `vcs/VcsProcess.ts`, `GitVcsDriverCore.execute` | errors carry upstream's `_tag` and message |
| Repository | `vcs/GitVcsDriver.ts` | `detect_repository`, `init_repository`, `list_workspace_files`, `list_remotes`, `filter_ignored_paths` |
| Checkpoints | the driver's `checkpoints`, `checkpointing/Diffs.ts` | `capture_checkpoint`, `restore_checkpoint`, `diff_checkpoints`, `list_authored_paths`, `delete_checkpoint_refs`, `checkpoint_ref` |
| Worktrees | `createWorktree`, `vcs/worktreeRemoval.ts` | `create_worktree`, `remove_worktree`, `prune_worktrees`, `list_worktree_paths` |
| Base refs, branches | `GitVcsDriverCore.ts` | `resolve_worktree_base_remote`, `fetch_worktree_base_commit`, `resolve_remote_tracking_commit`, `rename_branch`, `delete_local_branch` |
| Branches of pull requests | `GitVcsDriverCore.ts`, `git/GitManager.ts` | `change_requests.rs`: fetches into a branch or as a commit, `ensure_remote`, `set_branch_upstream`, `refresh_checked_out_branch` (only what loses nothing) |
| Branch names | `packages/shared/src/git.ts` | functions in `naming.rs` |
| Status | `statusDetails*`, `saveIndexRefresh`, the upstream fetch | `status_details`, `status_details_local`, `status_details_remote`, `current_branch`; timings for the broadcaster in `refresh` |
| Files of a moved thread that are as Git stores them | none | `as_stored.rs`: `list_as_stored`, `as_stored_list`, `as_stored`, `all_but`, `index_as_stored`; see `talia-handoff.md`. A commit asks for the list with one `rev-parse` for each staging, and without one does what upstream does |
| Refs | `listRefs`, `readRefSnapshot` | `list_refs`, `status_refresh_refs`, `ref_snapshot`, `refs_digest`, `invalidate_refs`, `refs_generation` |
| Create, switch | `createRef`, `switchRef` | `create_ref`, `switch_ref`, `list_local_branch_names` |

Cancel `create_worktree` with the token, not by dropping the future: only the
former removes the half-made worktree and branch.
`git branch` itself is not stopped by the token (upstream: uninterruptible), so
the cleanup knows whether the branch is its own; `WorktreeEvent::BranchCreated`
comes right after it.

## Proof

`tests/upstream/record.sh` runs upstream's driver under Node on the cases of
`cases.py`; `tests/it` builds the same repositories and compares answers, refs,
commits, index, files and leftovers. Folder-name hashes depend on the temporary
root, so both sides replace the hash they expect with `<hash>`.

`status/branch.rs` is `readBranchChangeTotals`: the branch's `+N −M` against its
base, untracked files included, with upstream's pause after a failed read. Not
ported: upstream's private LFS storage for these reads.

## Left of the git panel

In this order. Line numbers are in `GitVcsDriverCore.ts` at the pin.

1. Review diffs: `getReviewDiffPreview` (~7863), `getReviewDiffFileContents`
   (~9361), `getReviewBranchCommits` (~7750).
2. Stage and commit: `prepareCommitContext`, `commit`, hook progress.
3. Push and pull: `pushCurrentBranch`, `pullCurrentBranch`, the push hook
   limits, `autoPullDefaultBranch`.
4. Log (`readRangeContext`; confirm that is what the panel reads).
5. Clone (`sourceControl`'s repository service, without the forges).

Output that is not UTF-8 is read line by line as GB18030 or EUC-KR
(`git_text.rs`, `decodeGitText`). A status scan has git-lfs storage of its own
and, without a submodule, may use the repository's monitor and untracked cache
(`status/scan.rs`). Background fetches are followed by a repack when due
(`status/repack.rs`).

The index refresh works on a copy, `index.talia-refresh-<pid>-<n>`, numbered
for the whole process. It and git's `.lock` of it are removed also when the
read is dropped. git is then sent SIGTERM and not waited for, so a system
call it is in at that moment can still make one of the two again.

Swapping a refreshed copy in takes git's lock for a moment, here and in the
refresh of a new worktree. A reader that finds an `index.lock` waits for such a
swap and looks again (`worktrees::is_locked`), with one mutex for the whole
process, because features have drivers of their own. talia's commits and pull
request checkouts hold the lock too: those are not waited for.

## A run given up

A dropped run sends its group SIGTERM, so that git removes its lock files, and
a thread of its own sends SIGKILL a second later, then reaps the child
(`process.rs`). The child is not reaped before that, so its id cannot be
anybody else's. A process about to exit calls `wait_for_abandoned`, as
`talia-server` does after ending its runtime; `std::process::exit` (asked to
stop twice) does not, and a child that ignores SIGTERM stays then. git acts on
SIGTERM within milliseconds but not at once: a git started in the same folder
in that moment can find the lock and fail (a checkpoint capture tries again).

## The checkout cache (`fastWorktreeCheckout`)

`checkout_cache/` is upstream's `worktreeCheckoutCache.ts`, under
`<base>/caches/worktree-checkouts`. Only macOS can clone a folder
(`rustix::fs::fclonefileat` on a descriptor of the folder, file or link), so
only there is the capability sent; elsewhere the setting does nothing. All its
deletes and renames are in `disk.rs`, but for the rollback's
`git worktree remove --force --force` (`git.rs`).

Unlike upstream:

- A worktree that is being filled is locked and its `index` takes its name
  last, so a killed server leaves what reads as half made. The rollback removes
  it with the lock on. After a kill while moving from an older cached commit,
  talia does not clean up by itself: the person removes the worktree with the
  command in the sentence. The rollback moves the files out one by one, so it
  deletes the record's `index` first.
- A build whose checkout settings changed meanwhile is dropped (upstream
  publishes it under the old fingerprint).
- `attr.tree` and `refs/replace` make the cache step aside.
- A folder that is already there, though empty, is left to `git worktree add`.

As upstream: a file changed in the cache with the same size and time is not
noticed, and a sparse worktree is checked out by git.

## Approved push hooks

`actions/hooks.rs` is `readPushHooks` and the approved push of
`GitVcsDriverCore.ts`: what a push would run (`pre-push`,
`reference-transaction`, the script behind a husky shim, configured hooks), a
digest of it, and a push that runs only hooks with that digest, started through
launchers in the server's state directory. `it::upstream`'s `push_hook_files`
and `push_hook_configuration` compare what is found and what the digest is taken
over with upstream's driver.

Hooks that are switched off or taken from the approved folder are named with
`-c core.hooksPath=` on git's command line, which an inherited
`GIT_CONFIG_PARAMETERS` cannot undo.

What an approval does not hold, all as upstream:

- A hook file can be swapped between the last look and git's start of it, and
  what a hook calls is not in the digest.
- An approval is not tied to the branch.
- Nothing is asked about other programs a push starts: credential helpers,
  `core.sshCommand`, `ext::` remotes.
- The question of an ACP agent becomes a card that `t3_pending_request` may
  answer.

## Missing

- Pull requests and forges (left out on purpose), so also `GitManager`'s status
  cache.
- The status stream, its watchers, pollers and auto pull: `talia-vcs`. It must
  also take upstream's checkout lease around `create_ref` and `switch_ref`, and
  refresh status after them.
- The background fetch downloads into an object folder of its own
  (`status/objects.rs`), as upstream: a `reference-transaction` hook there takes
  the download over before a ref moves, git before 2.28 or a `noexec` mount gets
  upstream's dry run and sealed fetch, and the folder always goes. One thing
  differs: a `.keep` is not taken over. A server that is killed leaves the folder
  (`objects/tmp_objdir-talia-*`) for `git gc`. Not tested: alternates, the sealed
  second fetch, a promisor remote, a fetch ended by the time limit.
- A push differs in one case, on purpose. A private pull request of TanStack Source has its
  commits in a repository of its own (`owner/name.private`). A branch that follows that
  repository is pushed there, whatever its name and the push defaults; upstream publishes it to
  the public remote. Any other push is looked at first (`actions/private.rs`): one that would
  take private work somewhere else is refused, with the reason and the way out.
  - Private is what the private repository's refs hold or held and the local branches that go
    there: the commits, their files and folders, and the same commits written again (author,
    time and subject stay in a rebase). A branch is private too while git's own words in its log
    show that it was made from, or merged with, something of the private remote that is not
    public, and it was at no public commit since; what a reset took away counts only by its files.
  - Public is what the target has, and the public repository beside the private one. A file or folder
    that matches a private one is looked up in the public history before it counts.
  - The branch's own `pushRemote` is the user's word and wins. `talia-git-actions`
    (`keep_private`) sets it to the private remote, for git's own push too, and with it the note
    `branch.<name>.talia-private`, which stays when the remote is removed.
  - The commit that was looked at is what is pushed, so a hook then sees it instead of the
    branch's name.
  - A repository without a private remote and without a note is pushed as before.
  - `publish_refusal` asks the same before `publishRepository` makes a repository.
  - Not known, and so pushed: private work in a repository whose private remote was removed, on a
    branch without the note (made by hand); private work whose refs are pruned and that was
    written again with another subject and other files, or fetched without a branch or a remote
    that names it (`FETCH_HEAD`); private refs fetched to a place outside `refs/remotes/`; a private remote that only ssh's settings or another
    worktree's settings name; an `origin` that was the private repository and was given the
    public address; a `git push` in a terminal.
  - Refused though public: a branch with a commit or a file that the private side has and the
    target does not have yet, as when a private pull request was made on unpushed work, or a
    short file (`.nvmrc`) that is the same on both sides.
- That note goes along (`actions/note.rs`). A branch talia makes from a local branch with it
  gets it too (new worktree, `create_branch`, `create_ref`, the git menu's branch for a commit, a
  recreated worktree; `git branch -m` moves it by itself), and one that cannot be given it is not
  kept. A TanStack Source checkout of a `.private` head writes it, and a move takes it to the
  other machine (`talia-handoff.md`). A branch made from a remote's ref or a commit gets none.
  Reading it is one `git config` per new branch (about 5 ms on the loaded build machine).
- Status differs from upstream where it only costs speed or disk: repository paths
  and the base branch are not cached. A failed branch listing is retried at once, where
  upstream repeats the error for 30 seconds.
- Speed only: upstream's kept capture index
  (`copyCheckpointRefIfUnchanged` goes with it).
- Repository hook limits beyond the approved push and the status fetch (which
  gets no hook file and no hook of Git's configuration, also of a bare
  repository's own, which upstream does not find), and macOS and Windows
  special cases (fsync retry, `xcrun` shim, long paths).
- Setup scripts and `worktreeLayout` are not git's; they belong to the server,
  as does `CheckpointService`'s orchestration.
- Not compared with upstream: diffs given a `range`, submodule progress lines,
  checkout progress, cancellation, the fetch retry, the refresh timings, and the
  fetch's ssh environment.

## What surprised us

- A status answer can name 100,000 files. Its counts are merged with a map and a
  set (`status/files.rs`), on a blocking thread; searching a list for each file
  took minutes.
- A status read can be dropped at any wait: a client that interrupts or goes
  away, or a poll that is stopped, aborts the task. What it leaves in `.git` is
  removed by a guard, not by the end of the function.

- Upstream has two git environments. The driver runs `git -C` with
  `LANGUAGE=C`, a discovery ceiling and `VcsProcess*` errors; the worktree and
  panel code runs in `cwd` with `GIT_OPTIONAL_LOCKS=0` and `GitCommandError`.
- A turn that changes branch gets a second, turn-start commit, found through a
  `T3-Head-Moved-At` trailer.
- Removing a worktree is not `git worktree remove`: upstream repeats git's
  refusals, moves the folder aside whole, and only then lets git forget it. When
  that stops half-way the error's `cause` and the log say where the files are;
  the detail, which is all that the app shows, is upstream's.
- `t3.json` with one invalid field counts as no file at all.
- The list of branches reads the current one on every call, because its cache
  outlives a checkout made in a terminal.
- A bare repository is refused (`safe.bareRepository=explicit`), by upstream's
  list too.
- Newer git makes `refs/remotes/<name>/HEAD` on fetch; recorded snapshots drop
  it, so they hold on both.
- Effect's `HostProcess` references are read once per process, so a recorder
  must provide them per case.

## Prepared checkpoints

`prepare_checkpoint` (`checkpoints/prepared.rs`) keeps one folder's index read to
HEAD, made in the git directory with an empty work tree, and the next capture of
that folder takes it while the user's index, HEAD and the deciding config are what
they were. Not for a folder inside a repository, a sparse checkout, a repository
with configured hooks or flagged entries. Proof: the `prepared_draft` case
against upstream's driver, and `tests/it/prepared.rs` for when it is used. It
holds no file's content, so a capture that takes it still reads the work tree.
Upstream's later captures start from its kept index instead, which under
`core.trustctime=false` misses an edit of the same size and time; talia reads it.

## What the redesigned web app reads

- A file of the working tree says how it changed (`status`), and a branch when
  its last commit was made (`lastCommitAt`). The pin's decoder drops both; the
  expected answers are recorded from the redesign tree.
