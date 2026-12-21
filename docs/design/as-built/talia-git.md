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
| Branch names | `packages/shared/src/git.ts` | functions in `naming.rs` |

Cancel `create_worktree` with the token, not by dropping the future: only the
former removes the half-made worktree and branch.

## Proof

`tests/upstream/record.sh` runs upstream's driver under Node on the cases of
`cases.py`; `tests/it` builds the same repositories and compares answers, refs,
commits, index, files and leftovers. Folder-name hashes depend on the temporary
root, so both sides replace the hash they expect with `<hash>`.

## Missing

- The git panel: status and its stream, list refs, review diffs, switch and
  create ref, commit (with hook progress and limits), push, pull, log, clone.
  `vcs.*`, `review.*` and `git.runStackedAction` mostly wait on these.
- Pull requests and forges (left out on purpose).
- Speed only: upstream's kept capture index and prepared checkpoints
  (`copyCheckpointRefIfUnchanged` goes with them), its checkout cache, and the
  background re-refresh of a new worktree's index (only the waiting form is
  here).
- Repository hook limits, git-annex's symlinked `.git`, and macOS and Windows
  special cases (fsync retry, `xcrun` shim, long paths).
- Setup scripts and `worktreeLayout` are not git's; they belong to the server,
  as does `CheckpointService`'s orchestration.
- Not compared with upstream: diffs given a `range`, submodule progress lines,
  checkout progress, cancellation, and the fetch retry.

## What surprised us

- Upstream has two git environments. The driver runs `git -C` with
  `LANGUAGE=C`, a discovery ceiling and `VcsProcess*` errors; the worktree and
  panel code runs in `cwd` with `GIT_OPTIONAL_LOCKS=0` and `GitCommandError`.
- A turn that changes branch gets a second, turn-start commit, found through a
  `T3-Head-Moved-At` trailer.
- Removing a worktree is not `git worktree remove`: upstream repeats git's
  refusals, moves the folder aside whole, and only then lets git forget it.
- `t3.json` with one invalid field counts as no file at all.
- Effect's `HostProcess` references are read once per process, so a recorder
  must provide them per case.
