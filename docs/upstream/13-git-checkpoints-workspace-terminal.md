# Git, checkpoints, worktrees, workspace files, terminals, processes
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: `apps/server/src/` — `vcs/` (VcsProcess, VcsDriver, GitVcsDriver 355–3027, GitVcsDriverCore partial, worktreeRemoval, removeEmptyDirectory, CheckoutCloner, checkpointCaptureIndex partial, worktreeCheckoutCache header), `orchestration-v2/` Checkpoint{Service,CaptureService,RollbackService}, `checkpointing/` (CheckpointDiffQuery, Diffs), `workspace/` (TaskFolders 1–1103, LayoutCommandApprovals, workspaceLease, WorkspaceSearchIndex partial, WorkspaceFileSystem 1–160 + grep, WorkspaceEntries/WorkspacePaths/KnownWorkspaces interfaces, IgnorePatterns header), `terminal/` (Manager partial, NodePtyAdapter, OutputProtocol), `process/` (ProcessLauncher, providerProcesses, launchedChild, agentScope partial, NonBlockingSpawner partial), `processRunner.ts`, `worktreesDirectory.ts`, `noCopyOnWrite.ts`, `watchDirectoryReplacements.ts` partial, `os-jank.ts` partial, `storageCleanup.ts` partial, `VcsStatusBroadcaster.ts` partial, `GitManager.ts` partial; `packages/shared/src/shell.ts` partial; `native/resource-monitor/src/main.rs` head; docs `terminal.md`, `multi-repo-projects.md`, `source-control.md`, `diffs.md`, `project-settings.md`, `t3-json.md`, checkpoint section of `01_architecture.md`. Exact line ranges are listed under "Files read" at the end.
- Pass: first pass (most of GitVcsDriverCore.ts, and all of project/, pullRequest/ and sourceControl/, were not read)

All server paths below are relative to `apps/server/src/` unless they start with `packages/` or `native/`. Anything not verified by reading code is marked **inferred**.

## Summary

- **Git is driven only through the `git` CLI.** No libgit2, no isomorphic-git. There are two execution paths, `VcsProcess` and `GitVcsDriverCore.executeRaw`. Each has its own semaphores, timeouts, output caps and a hardened environment. Wire compatibility depends on matching exact command lines and parsing git's English stderr.
- **A checkpoint is a real commit under a hidden ref:** `refs/t3/orchestration-v2/checkpoints/<b64url(first 32 hex of sha256(scopeId))>/ordinal/<n>`.
  - It is built with a temporary index and a private quarantine object directory, and the objects are then moved into the shared store.
  - Capture, restore, diff, authored-path filtering and ref garbage collection make this the largest and riskiest area. The checkpoint code in `vcs/GitVcsDriver.ts` alone is about 2,900 lines.
- **Worktree and task-folder paths are deterministic,** built from names plus sha256 hashes. Removal re-implements git's own safety checks. On macOS, APFS `clonefile` is called through FFI (ffi-rs).
- **Terminals use node-pty** plus a TypeScript mirror of libghostty-vt's parser state, used to trim scrollback safely. Output streams are ack-windowed, scrollback is bounded, and history is persisted to files.
- **Process management:** the Linux launcher, systemd slices and the provider-ownership registry are no-ops on macOS. What matters on macOS is the login-shell environment capture, the `processRunner` limits, and SIGTERM-then-SIGKILL kills.

## Git invocation

### Path 1: `vcs/VcsProcess.ts` (read fully)

`VcsDriver` and all checkpoint operations use this path.

- **Concurrency:**
  - One semaphore of 8 permits covers all git commands.
  - Non-git (forge CLI) commands have their own semaphore of 4.
  - Background non-git commands have their own semaphore of 3.
- **Limits:**
  - Default timeout is 30s.
  - Default max output is 1MB. Output beyond that is truncated, and a truncation flag is returned.
- **Retries:** checkpoint-capture commands retry twice, 75ms apart, when stderr shows a transient lock or ENOENT.
- **Timeout kill:** SIGTERM first, then SIGKILL after 1s. The grace period lets git remove its lock files.
- **Environment:** sets `LANGUAGE=C` so stderr is in English and can be parsed.

### Path 2: `vcs/GitVcsDriverCore.ts` `executeRaw` / `execute`

Read: lines 1241–1840. The file is 10,114 lines, so this is partial.

- **Concurrency:**
  - A global semaphore of 8 for user-triggered work and 2 for background work.
  - The semaphore applies only when the command's timeout is at most the 30s default. Long fetches and `worktree add` (which has no timeout) bypass it.
- **Progress:** parsed from trace2 output.
- **Hook policy:** applied to every call (see below).
- **Shared-config writes:** an optional lock per common dir for writes to shared config (`writesSharedConfig`).
- **Environment:** sets `GIT_OPTIONAL_LOCKS=0`.

### Environment hardening on every git call

**Unset variables** (inherited values would redirect git):
- `GIT_DIR`
- `GIT_WORK_TREE`
- `GIT_COMMON_DIR`
- `GIT_INDEX_FILE`
- `GIT_OBJECT_DIRECTORY`
- `GIT_ALTERNATE_OBJECT_DIRECTORIES`

**Injected config.** Config goes through `GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_n` / `GIT_CONFIG_VALUE_n`, appended after any inherited count, not replacing it:
- `safe.bareRepository=explicit`
- `maintenance.auto=false`
- `gc.auto=0`

**`WORKSPACE_GIT_HARDENED_CONFIG_ARGS`** adds `-c core.fsmonitor=false -c core.untrackedCache=false` on workspace commands.

**Non-interactive authentication for background fetch** (`GitVcsDriverCore.ts` 2117–2195):
- `GCM_INTERACTIVE=never`
- `GIT_ASKPASS=""`
- `GIT_TERMINAL_PROMPT=0`
- `SSH_ASKPASS=""`
- `SSH_ASKPASS_REQUIRE=never`
- The SSH command and SSH variant are pinned from system/global config only, not from repo config.

### Lock contention

- index.lock contention is detected with the regex `fatal: unable to create '…/index.lock': file exists`.
- The user-facing text is `GIT_INDEX_LOCKED_DETAIL`.

### Hook policy (`RepositoryHooks`, Core 1–100 and 1241–1840)

- **Values:** `all` (the default), `none`, or `approved-push {digest}`.
- **`none`:** `-c core.hooksPath=/dev/null`, plus `hook.<name>.enabled=false` for each configured hook.
- **`approved-push`:**
  1. Computes a sha256 digest over the `pre-push` and `reference-transaction` hook files, including husky "h" shims, plus `hook.*` config (git 2.54+).
  2. Writes launcher scripts into `<stateDir>/push-hooks/push-*`.
  3. Probes that a script in that directory can execute.
  4. Re-checks the digest just before the push.
- **Who uses it:** only `createPullRequest` sets a non-default policy. This was verified by grep, not by reading the whole PR flow.

### Durable writes

- Flags: `-c core.fsync=objects,reference -c core.fsyncMethod=fsync`.
- On darwin, `-c core.fsyncMethod=batch` is used instead.
- If macOS rejects a full fsync, the command is retried with `writeout-only`.

## Git operation inventory

These come from the Core ranges I read: 4404–4853 (commit staging, `prepareCommitContext`, `snapshotCommitIndex`), a grep pass over 4900–5760 (commit and push), and 8713–9222 (`createWorktree`, `fetchRefIntoBranch`, `refreshCheckedOutBranch`, the start of `fetchRemote`).

### Status

- `status --porcelain=v2 --branch` and `status --porcelain=v1 -z`.
- `rev-parse` variants.

### Commit

- Staging: `add -A [--pathspec-from-file]`.
- Commit: `commit -m <subject> -m <body> [--only <paths>]`.
- Refuses a commit of user-selected files while `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD` or a sequencer is in progress.
- Checks for conflict markers with `diff --check`.
- Snapshots the real index under `index.lock` and restores it if the commit fails (`snapshotCommitIndex`).
- `prepareCommitContext` uses a temp index and private objects. Its patch is capped at about 49KB.

### Push

- `push -- <remote> <sha>:refs/heads/<branch>`, with no timeout.
- Refuses a detached HEAD or an unexpected branch.

### Pull

- `pull --ff-only` only.

### Fetch

- `fetch --quiet -- <remote>`, with a 5-minute timeout.
- `fetch --no-tags +<ref>:refs/heads/<b>` (`fetchRefIntoBranch`).
- Background repack, at most hourly, when there are 50 or more packs or about 6,700 or more loose objects (`VcsStatusBroadcaster.ts` constants):

  ```
  git --git-dir <common> repack -d -l -q --geometric=2
  ```

### Worktrees

- Create:

  ```
  worktree add [--no-checkout] [--lock --reason t3-create-<uuid>] -- <path> <ref>
  ```

  - Runs with `-c checkout.workers=…`, no timeout, and `GIT_PROGRESS_DELAY=0` so progress is reported.
- Then, as needed:
  - `sparse-checkout set --no-cone --stdin`
  - submodule update
  - index refresh
- Remove: `worktree remove` and `worktree prune`.

### refreshCheckedOutBranch

1. Take `index.lock` by copying the index with `COPYFILE_EXCL`.
2. Run `read-tree -m -u <from> <to>` with `GIT_INDEX_FILE=<lock>`.
3. Run `update-ref`.
4. Rename the lock over the index.

### Branch config keys

- `branch.<b>.t3-merge-base`
- `branch.<b>.t3-merge-base-ref`

### Hidden refs outside checkpoints

- `refs/t3code/pre-refresh`
- `refs/t3code/handoff/...`
- `refs/t3/review-guide/<runId>/base`
- Legacy: `refs/t3/checkpoints/<b64(threadId)>/turn/...`

### Not used

- No stash, rebase or merge was found in the parts I read.
- Merging a PR goes through the forge. **Inferred** for the unread parts of Core.

## Checkpoints (exact mechanics)

### Contract (`vcs/VcsDriver.ts`, read fully)

- `CHECKPOINT_REFS_PREFIX = "refs/t3/orchestration-v2/checkpoints"` (line 14).
- `CHECKPOINT_DIFF_MAX_OUTPUT_BYTES = 10_000_000` (line 63).

`VcsCheckpointOps` (lines 95–141) has these operations:
- `captureCheckpoint`
- `resolveCleanHead`
- `captureHeadCheckpoint`
- `hasCheckpointRef`
- `copyCheckpointRef`
- `copyCheckpointRefIfUnchanged`
- `restoreCheckpoint`
- `diffCheckpoints`
- `listAuthoredPaths`
- `deleteCheckpointRefs`

`VcsCheckpointRange` (lines 29–41) has these fields:
- `from`: the previous checkpoint, or its turn-start commit after a branch switch.
- `to`
- `fromCapturedAt`: epoch seconds.
- `startHead` and `endHead`: the first-parent HEADs, empty when there are none.
- `unchanged`

Ranges hold commits, not refs, so a later capture cannot move them.

`VcsDriver` also exposes:
- `execute`
- `detectRepository`
- `isInsideWorkTree`
- `listWorkspaceFiles`
- `listRemotes`
- `filterIgnoredPaths`
- `initRepository`

### Ref naming

- Format: `refs/t3/orchestration-v2/checkpoints/<base64url(first 32 hex chars of sha256(scopeId))>/ordinal/<n>`.
- A `pre-rewind` ref name is also used, during restore.

### Capture (`vcs/GitVcsDriver.ts` 1368–2227, `capture.once`, read fully)

1. If `excludePaths` is non-empty, filter it through `check-ignore`.
2. Run a single rev-parse:

   ```
   rev-parse --path-format=absolute --git-common-dir --git-path index --show-toplevel --show-prefix --verify --quiet HEAD
   ```

3. Run these in parallel:
   - The HEAD reflog:

     ```
     log --walk-reflogs -n 512 --date=unix --format=%H %gd %gs HEAD
     ```

   - `config --null --get-regexp` for sparse-checkout, autocrlf, filter settings and similar.
   - `isWorkspaceIgnored`.
4. Create the temp index at `<commondir>/t3-checkpoint-index-<uuid>`.
5. Create a private object dir under `objects/tmp_objdir-t3-checkpoint-*`. The capture environment sets:
   - `GIT_INDEX_FILE` = the temp index
   - `GIT_OBJECT_DIRECTORY` = the private dir
   - `GIT_QUARANTINE_PATH`
   - `GIT_ALTERNATE_OBJECT_DIRECTORIES` = the quoted shared objects dir
   - author and committer `T3 Code <t3code@users.noreply.github.com>`
   - `lfs.storage` pointed at a private LFS dir
6. Prepare the index:
   - If a kept capture index exists at `<commondir>/t3-checkpoint-indexes/<hash>-<hash>`, claim it. At most 32 are kept, with a 14-day idle expiry (`checkpointCaptureIndex.ts`, first 140 lines read).
   - Otherwise copy the user's index, keeping its mtime minus 1s for racy-git, then run `read-tree --reset HEAD`.
   - Re-add entries flagged assume-unchanged or skip-worktree with `update-index --index-info`.
   - Fall back to `read-tree HEAD`.
   - A non-cone sparse checkout refuses the rebuild.
7. Set the index config flags:
   - `core.fsmonitor=false`
   - `sparse.expectFilesOutsideOfPatterns=false`
   - `core.splitIndex=false`
   - `splitIndex.sharedIndexExpire=never`
   - `core.ignorestat=false`
8. Stage the files:
   - `add -A -- . :(exclude,literal)<nested>` with `-c core.safecrlf=false`.
   - Add `--sparse` for a sparse checkout.
   - Use `-u` when the workspace itself is ignored.
   - If staging fails, find untracked embedded repos that have no HEAD (at most 64 candidates within a 5s budget), exclude them, and retry with `--ignore-errors`.
9. Run `write-tree`.
10. Handle branch switches. If the reflog shows a `checkout: moving from` entry since the previous checkpoint's trailer `T3-Head-Moved-At: <unix> <count>`:
    - Build a "turn start" commit by applying each switch's `diff-tree -r` onto the previous tree, skipping gitlinks.
    - Commit it with parents: landed-on HEAD, then the previous checkpoint.
11. Create the checkpoint commit:

    ```
    commit-tree <tree> -p HEAD [-p <turnStart>] -m "t3 checkpoint ref=<ref>[\n\nT3-Head-Moved-At: <unix> <count>]"
    ```

12. Publish the LFS objects.
13. Hardlink, or rename, the private loose objects and packs into the shared objects dir.
    - Pack files go in the order `.keep`, `.promisor`, `.rev`, `.idx`, `.pack`.
    - This step runs uninterruptibly.
14. `update-ref <ref> <commit>`.
15. Save the kept index as a hardlink.
16. Return the range `{from, to, fromCapturedAt, startHead, endHead, unchanged}`, or null when there is no previous checkpoint.
17. Submodules (when `.gitmodules` exists) are captured recursively under the same ref name. If a submodule capture fails, its ref is deleted.

### Cheaper capture variants (GitVcsDriver.ts)

- **`resolveCleanHead`** runs:

  ```
  status --porcelain=v2 --branch --untracked-files=normal --ignore-submodules=none
  ```

  - Uses `GIT_OPTIONAL_LOCKS=0` and a 4KB output cap.
  - Returns null when any non-header line appears or when flagged index entries exist.
- **`captureHeadCheckpoint`** runs `commit-tree <head>^{tree} -p <head>`.
  - Sets `GIT_COMMITTER_DATE=@<seenAt>` when given, so a late snapshot does not postdate commits the turn made.
- **`copyCheckpointRef`** runs `update-ref <to> <commit> ""`, which creates the ref only if it is absent.
  - Returns false, copying nothing, when the source is absent or the folder holds populated submodules.
- **`copyCheckpointRefIfUnchanged`** uses the kept capture index to decide "unchanged" for the price of one status.
  - Returns false if a file, HEAD or a submodule changed, or if that cannot be told without a full capture.

### Restore (GitVcsDriver.ts)

1. `ls-files --cached --with-tree=<c>`.
2. Restore files and index:

   ```
   restore --source <c> --worktree --staged [--ignore-skip-worktree-bits] -- . <exclusions>
   ```

3. For a sparse checkout, `sparse-checkout check-rules` finds paths manually marked skip-worktree.
4. Recreate the cwd directory if it is gone.
5. Run `clean -fd`, repeated up to 4 passes. Removing a `.gitignore` exposes the files it hid.
6. Run a `clean -dn` check. It fails the restore if anything remains.
7. Run `reset --quiet -- <scope>`, so the index returns to HEAD. This also runs in a finalizer if the restore is interrupted after it began changing files.
8. Submodules are restored recursively.

### Diff (GitVcsDriver.ts)

```
-c diff.relative=false -c diff.suppressBlankEmpty=false diff --patch|--numstat -z --no-color --no-ext-diff --no-textconv --submodule=short --src-prefix=a/ --dst-prefix=b/ [--ignore-all-space] <from>^{commit} <to>^{commit} -- :(top,literal)<paths>
```

- Max 10,000,000 bytes.
- Patch output is truncated at the cap; numstat output errors instead.
- An empty `filePaths` list yields an empty diff (`VcsDriver.ts` line 74).

### listAuthoredPaths

- Excludes commits imported by fetch, pull or rebase.
- Uses reflogs and `for-each-ref --contains`.
- On git 2.36 or newer it uses `--diff-merges=remerge`. Otherwise it uses `--cc` plus a fallback based on paths shared with the merge.

### deleteCheckpointRefs

- Runs `update-ref -d` for each ref.
- Then recurses into submodules when gitlinks exist.

### Orchestration layer

**`orchestration-v2/CheckpointService.ts`** (read fully):
- A KeyedLock per cwd.
- The baseline capture has a 5s budget and is skipped after 2 or more capture timeouts.
- Repository scopes:
  - One per tracked git folder, with id `repository:<path>` and kind `manual`.
  - Nested scope paths are excluded unless they are submodules.
- `restore`:
  1. Validate every target.
  2. Per folder, capture a `pre-rewind` ref (reusing one if it exists), then restore.
  3. On error, restore the snapshots in reverse order.
  4. Delete the pre-rewind refs, unless restoring one of them failed.

**`orchestration-v2/CheckpointCaptureService.ts`** (read fully):
- Runs as an outbox effect after a turn ends.
- Materializes the ordinal-0 and previous baselines.
- Captures the root and repositories with concurrency 6.
- Under the thread lock, commits these events:
  - `checkpoint.captured`
  - a `turn-item` of type checkpoint
  - `run.updated`

**`orchestration-v2/CheckpointRollbackService.ts`** (read fully):
1. Validate the target and the active provider.
2. Recreate missing managed worktrees or task folders: `worktree prune`, then `createWorktree` with `refreshIndexBeforeReturning`. A leftover folder without `.git` is moved aside to `.t3-replaced-*`.
3. Refuse a shared workspace.
4. Open the provider session and call `session.rollbackThread`. This happens **before** `checkpoints.restore`.
5. Write the events.
6. Run `deleteStaleRefs` and `discardRepositorySnapshots`.

The whole operation is wrapped in `withWorkspaceLease` and `withCheckpointRestoreReservation`. The reservation blocks turn starts on overlapping paths.

**Ref garbage collection** (`storageCleanup.ts` `cleanCheckpointRefs`; lines 955–1044 and 2170–2320 read):
- Applies to deleted threads that are not fork ancestors and have no pending or running outbox effects.
- Matches ref prefixes per common dir.
- Deletes with `update-ref --no-deref -z --stdin`.
- Also removes kept capture indexes.

## Worktrees and task folders

### Managed worktree path (`worktreesDirectory.ts`, read fully)

- Format: `<worktreesDir>/<repoName>/<branch with "/"→"-", truncated to 23 bytes>-<first 16 hex of sha256(commonDir + "\0" + branch)>`.
- `worktreesDir` defaults to `<baseDir>/worktrees`, which is `~/.t3/worktrees`.
- Suffixes `-2`, `-3`, … are added when the path is taken.
- `isManagedWorktreePath`: the path must be exactly two segments under a managed root, after real-path resolution.

### Removal (`vcs/worktreeRemoval.ts`, read fully)

This mirrors git's own safety checks, then deletes the folder itself.
- Validates the admin dir and its backlink, using a dev+inode comparison on POSIX.
- Respects the `locked` file.
- Refuses submodules, and refuses dirty status unless forced.
- Deletes the children, then `.git` last.
- Calls `git --git-dir=<common> worktree remove`.
- Handles a git-annex symlinked `.git`.
- Has a 5-minute timeout.

`vcs/removeEmptyDirectory.ts` (read fully) is the helper for empty parent directories.

### Fast checkout (`vcs/CheckoutCloner.ts`, read fully)

On macOS, copies a checkout with APFS `clonefile`:
- Called through ffi-rs from `/usr/lib/libSystem.B.dylib`.
- Uses the `CLONE_NOFOLLOW` flag.
- Runs on a new thread.

`worktreeCheckoutCache.ts`: only the header was read; its internals were not.

### Task folders (`workspace/TaskFolders.ts` 1–1103)

- **Path:** `<parent>/<basename(anchor)>/<prefix>-<first 16 hex of sha256(projectId + "\0" + anchor + "\0" + branch)>`, claimed atomically with `mkdir`.
- **Contents:**
  - Plain folder entries are symlinked to the originals.
  - Repositories get worktrees, created with concurrency 4.
- **Branch names:** at most 50 attempts, with `-N` suffixes.
- **Layout commands:**
  - Run with `sh -c` in the project root, with a 10-minute timeout and a per-project lock.
  - Environment variables:
    - `T3_PROJECT_ROOT`
    - `T3_WORKTREE_ROOT`
    - `T3_WORKTREE_PROJECT_PATH`
    - `T3_WORKTREE_BRANCH`
    - `T3_WORKTREE_BASE`
    - `T3_WORKTREE_REPOSITORIES`
- **Approval** (`workspace/LayoutCommandApprovals.ts`, read fully):
  - Stored as the sha256 of the exact command text in the SQL table `layout_command_approvals`.
  - Rechecked when the command's turn comes.
  - Agents need Full access and the default interaction mode.
  - Managed policy can disable layout commands.
- **Removal:**
  - Children first.
  - Nested holds are kept.
  - Links are removed.
  - Forced deletion happens only when no inspector is present.

### Workspace lease and local-changes check

- `workspace/workspaceLease.ts` (read fully): one lease per workspace path, used by rollback.
- Storage cleanup's `localChangesReason`:
  - `status --porcelain=v1 -z --ignore-submodules=none`, with untracked files included or excluded according to a setting.
  - A hidden tracked-change check.
  - Optionally `ls-files --others --ignored --exclude-standard --directory`, ignoring `node_modules`.

## Projects and files

### Not read

`project/*`, `orchestration-v2/ProjectStore.ts` and `KnownWorkspaces.ts` (beyond its interface) were not read. Everything about project records and setup scripts (`ProjectService`, `AgentSessionScanner`, `ProjectSetupScriptRunner`, `WorktreeSetupTracker`) is **inferred** from the docs. The docs read were `project-settings.md`, `t3-json.md` and `multi-repo-projects.md`; they describe a project as a root folder plus tracked repositories, with settings in `t3.json`.

### `workspace/WorkspaceFileSystem.ts` (lines 1–160 plus a grep)

- **Reads:**
  - Capped at `PROJECT_READ_FILE_MAX_BYTES = 1024 * 1024` (line 32).
  - Binary files are rejected with `WorkspaceBinaryFileError`, using `fileHeaderMimeType`.
- **Errors:**
  - `WorkspaceFileSystemOperationError`, whose operation is one of: `realpath-workspace-root`, `realpath-target`, `open`, `stat`, `read`, `close`, `make-directory`, `write-file`.
  - `WorkspaceFilePathEscapeError`
  - `WorkspacePathNotFileError`
  - `WorkspaceBinaryFileError`
- **Service:**
  - `getMetadata`.
  - `readFile`.
  - `writeFile`, which works only inside known workspaces (`KnownWorkspaces.assertContains`).
- **Path safety:**
  - Containment is checked on real paths (`isInsideRealRoot`, line 234).
  - A target that resolves outside the root is served `readOnly: true`, unless it is a network path (lines 380–392, 503).
  - Git metadata names are rejected, including the NTFS variants `.GIT` and `GIT~1` and names with trailing dots or spaces (lines 35–38). Bare repos are rejected too (line 243), and the path as named is also checked, because a `.git/config` symlink can resolve away the `.git` (line 575).
  - For creation, existing ancestors are resolved and dangling links rejected (line 524).
- **File handles:**
  - Files are opened with `O_NOFOLLOW` (lines 155, 636–643). `O_NONBLOCK` is used so a FIFO with no writer cannot hang a save (line 153).
  - A UTF-8 BOM is preserved on save (`startsWithUtf8Bom`).
  - `realpathWithFallback` handles Windows FUSE; it is not relevant on macOS.

### `workspace/WorkspaceEntries.ts` (interface and constants only)

- Operations: `browse`, `list`, `search`, `listIgnoredFiles`, `searchContents`, `refresh(cwd, mode?: "passive")`.
- Constants:
  - `IGNORED_FILES_LIMIT = 200`
  - `IGNORE_CHECK_CHUNK_SIZE = 1000`
  - `SYMLINK_RESOLVE_BATCH_SIZE = 64`
  - symlink target stat timeout 1s
  - `MAX_PENDING_SYMLINK_TARGET_STATS = 2`

### Other workspace helpers

- **`workspace/WorkspacePaths.ts`** (interface only): `normalizeWorkspaceRoot`, `resolveRelativePathWithinRoot`.
- **`workspace/IgnorePatterns.ts`** (header only):
  - Its own gitignore-syntax matcher for `.ignore` files, which git cannot evaluate.
  - Runs as an NFA, O(pattern × path), to avoid regex backtracking.
  - Wildcards consume UTF-8 bytes.
  - POSIX `[:class:]` is not supported.

### fff-node (`workspace/WorkspaceSearchIndex.ts`, lines 1–140, 920–950, 1100–1150, 1785–1870)

- Construction: `FileFinder.create({basePath, disableMmapCache, disableContentIndexing, aiMode: false})`.
- Calls: `fileSearch`, `directorySearch`, `mixedSearch`, `grepAsync`, `watchAsync`.
- Limits: index limit of about 25k entries, 15s scan timeout, 15-minute idle TTL.
- Fallback: `git grep --untracked -I -n -z -P|-F`.

### Change detection

- **`VcsStatusBroadcaster.ts`** (constants and lines 1195–1340):
  - `fs.watch` on the `.git` directory for `HEAD`, `index` and `HEAD.lock` removal.
  - Watches reftable `tables.list`.
  - Waits for `.git` to appear after `git init`.
  - Polls on an interval with backoff from 30s up to 15 minutes.
- **`watchDirectoryReplacements.ts`** (first 60 lines): watches the parent directory so a replaced directory is followed.
- fff-node has its own watcher.
- There is no chokidar or `@parcel/watcher`.

## Diffs

Sources: `checkpointing/CheckpointDiffQuery.ts` and `checkpointing/Diffs.ts`, both read fully.

- Only authored files are kept (via `listAuthoredPaths`).
- Pathspecs are batched at 24,000 characters.
- A total budget of 10MB is shared across the root and its repositories. Overflow is marked with `CHECKPOINT_DIFF_TRUNCATED_MARKER`.
- `ignoreWhitespace` defaults to true.
- Repository diffs report `name`, `repositoryPath`, `relativePath` and `diff`.

Not read:
- The review-diff code in Core (lines 6335–7800).
- Where the `diff` npm package (8.0.3) is used.
- The commit-message patch beyond its ~49KB cap.

## Terminals

Sources: `terminal/Manager.ts` (lines 100–440, 700–900, 1151–1450, 1860–2135, 2690–2790, 4300–4420); `terminal/NodePtyAdapter.ts` and `terminal/OutputProtocol.ts` (read fully); doc `terminal.md`.

### Shell selection

- Order:
  1. The `T3CODE_TERMINAL_SHELL` setting.
  2. `$SHELL`.
  3. `/bin/zsh`, `/bin/bash`, `/bin/sh`.
  4. The bare names.
- Each candidate is probed with `/bin/sh -c`, testing `-f` and `-x`.
- zsh gets `-o nopromptsp`. bash on darwin gets `-l`.

### Environment

- **Removed:**
  - `T3CODE_*`
  - `VITE_*`
  - `PORT`
  - `ELECTRON_*`
  - `TMUX*`
  - `STY`
  - `WINDOW`
  - `ZELLIJ*`
  - AppImage variables
- **Set:**
  - `TERM_PROGRAM=t3code`
  - `TERM_PROGRAM_VERSION`
  - `PortScanner.AGENT_THREAD_ENV=<threadId>`
  - `COLORTERM=truecolor`
  - `fish_features` with `no-query-term` appended
- The provider-instance environment is overlaid, and secret-backed names are unset.

### PTY and kill

- node-pty spawns with name `xterm-256color` and a default size of 120×30.
- The node-pty `spawn-helper` is chmodded to 755.
- Kill: SIGHUP, then SIGTERM, then SIGKILL after a 1s grace period.

### Scrollback (`BoundedTerminalHistory`)

- 5,000 lines and 8MiB, stored in 16KiB chunks.
- Trims only at the parser's ground state. The parser is a TypeScript port of libghostty-vt's state machine.
- Strips query and reply sequences: DSR, DA, DECRQM and OSC palette queries.
- Holds back an incomplete escape sequence.
- Neutralizes inherited history with a reset suffix.

### History persistence

- File name: `terminal_<b64url(threadId)>_<terminal>.log`, or a sha256-based name when that would exceed 143 bytes.
- Writes are debounced by 250ms.
- The file is appended until it reaches 2× `maxBytes`, then rewritten.

### Other behaviour

- Subprocess detection polls `ps` or the resource-monitor every 1s, backing off to 60s.
- Viewers:
  - The PTY is sized to the smallest attached viewer.
  - Query replies have one owner viewer.
- OSC 133 and 633 `D` marks carry the command exit code.

### OutputProtocol

- RPC ack window of 8 chunks or 64KiB per byte-windowed stream.
- A per-subscription queue of 8MiB. On overflow, the subscriber re-subscribes from a snapshot.
- Output is coalesced over 10ms.

## Process management

### `processRunner.ts` (read fully)

- Default timeout 60s.
- Max output 8MiB.
- `forceKillAfter` 1s.

### Linux-only pieces

- `process/ProcessLauncher.ts`: a helper process launcher.
- `process/agentScope.ts` (first 130 lines): systemd slices.
- `process/providerProcesses.ts`: ownership records that let the server kill provider processes left behind by a previous server.
- `process/launchedChild.ts` was also read fully.
- On macOS all of these are no-ops or a plain spawner (all read fully except `agentScope`).

### Login-shell environment (`os-jank.ts` `fixPath`, first 200 lines; `packages/shared/src/shell.ts`)

`readEnvironmentFromLoginShell`, `buildEnvironmentCaptureCommand`, `listLoginShellCandidates` and `readPathFromLaunchctl` were read.

- Runs `$SHELL -ilc <printenv capture>`:
  - 5s timeout.
  - Detached, and SIGKILLed on timeout.
  - One slow retry of 20s.
- Captured names:
  - `PATH`
  - `__MISE_DIFF`
  - `FNM_MULTISHELL_PATH`
  - `JAVA_HOME`
  - `T3CODE_FEATURE_FLAGS`
- Fallbacks: `launchctl getenv PATH`, then known CLI directories.
- `HOME` is filled from userInfo when missing.

### Not read

- `process/NonBlockingSpawner.ts`: only the first 60 lines were read.
- `SpawnWorker.ts` and `externalLauncher.ts` were not read.

## Native/FFI inventory

| Piece | Used for | Rust/macOS replacement |
|---|---|---|
| node-pty (native addon) | PTY spawn and resize | `portable-pty`, or `nix` `openpty`/`forkpty` |
| ffi-rs → `/usr/lib/libSystem.B.dylib` `clonefile` with `CLONE_NOFOLLOW`, on a new thread (`vcs/CheckoutCloner.ts`) | APFS fast checkout copy | `libc::clonefile` directly |
| ffi-rs, Windows registry (ManagedPolicy) | managed policy on Windows | not needed for macOS |
| koffi | listed in package.json; use not traced | to check |
| `@ff-labs/fff-node` (native) | fuzzy file index, watcher and grep | Probably Rust underneath (**inferred**). Otherwise `ignore` + `nucleo` + `notify` + `grep-searcher` |
| libghostty-vt | Headers only on the server; the web client uses it; the server mirrors its parser in TypeScript | port the state machine, or use `vte` for ground-state detection |
| `native/resource-monitor` | already a Rust sidecar using `sysinfo` (from its `main.rs` head) | reuse |
| `noCopyOnWrite.ts` (`chattr` on btrfs) | Linux only | skip |
| `diff` npm package 8.0.3 | dependency; use not traced | to check |

## PR boundary (core vs deferrable)

`pullRequest/*`, `sourceControl/*`, `packages/source-control-core` and `packages/source-control-github` were **not read**; only their boundary and size were checked. `GitManager.ts` was read partially (lines 1030–1080 and 3490–3540).

**Core.** Local git state, hooks and push depend on these:
- commit
- push with the hook policy
- branch config keys
- the 4-permit forge-CLI semaphore that VcsProcess already models

**Deferrable (inferred):**
- PR creation, lookup and merge.
- The review guide.
- Forge API calls through `gh`-style CLIs.

These could be stubbed behind the source-control contract for the first macOS version, provided the client does not need them during startup. That proviso is not confirmed.

## Traps

1. **English stderr parsing.** It needs `LANGUAGE=C`, and the lock regex and "file exists" matching must be identical.
2. **Inherited `GIT_*` variables must be scrubbed.** `GIT_CONFIG_COUNT` must be appended to, never overwritten.
3. **Object quarantine order.** The move order (`.keep`, `.promisor`, `.rev`, `.idx`, `.pack`) must not be interrupted, or packs end up corrupt or orphaned.
4. **Racy-git.** The copied index's mtime must be set back 1s, or git treats stale entries as clean.
5. **Clean passes.** `clean -fd` runs up to 4 passes, followed by a `clean -dn` check. A single pass leaves files behind.
6. **The restore `reset` finalizer must run on interrupt.** Otherwise the user's index is left at the checkpoint tree.
7. **Rollback calls the provider's `rollbackThread` before restoring files.** This order matters for the recorded tests.
8. **Ref-name hash and trailer format must match exactly.** That is the base64url of the first 32 hex chars of sha256, and the `T3-Head-Moved-At: <unix> <count>` trailer. Otherwise old checkpoints cannot be read.
9. **fsync on darwin.** Use `core.fsyncMethod=batch`, and retry with `writeout-only` if a full fsync is rejected.
10. **The Core semaphore covers only commands with a timeout of 30s or less.** Long commands bypass it, so a naive semaphore port could deadlock behind fetches or worktree adds.
11. **Terminal history.** Trim only at the parser's ground state and strip query replies, or stale DSR replies are re-sent on reattach.
12. **Login-shell capture can hang.** It needs a detached process plus SIGKILL, i.e. a process-group kill.
13. **Sparse checkouts.** Non-cone patterns refuse the index rebuild, and the `--sparse` and `--ignore-skip-worktree-bits` flags are needed.
14. **Embedded repos without a HEAD break `add -A`.** They must be excluded, and the add retried with `--ignore-errors`.
15. **`copyCheckpointRef` must not create checkpoint refs when submodules are populated.** Submodules carry their own refs.
16. **Pushes and `worktree add` have no timeout.** Keep that, or long operations will fail.

## What a Rust port of this area needs

Sizes are rough estimates (**inferred**).

1. **`git_exec`** (~1.5k lines):
   - `tokio::process` with semaphores, timeouts, output caps and SIGTERM-then-SIGKILL.
   - Environment hardening and `GIT_CONFIG_*` injection.
   - A trace2 progress parser.
   - Hook-policy launchers.
2. **`checkpoints`** (~4k lines):
   - Capture, restore, diff, authored paths, garbage collection.
   - Kept indexes and quarantine moves (`std::fs::hard_link` / `rename`).
   - Shell out to git rather than using `gix` or `git2`, so behaviour stays byte-identical with upstream.
3. **`worktrees` and `task_folders`** (~2.5k lines):
   - Path naming with `sha2`.
   - Safe removal.
   - `clonefile` through `libc`.
   - Layout commands, with approvals in SQLite (`rusqlite`).
4. **`workspace_fs` and search** (~2k lines):
   - `O_NOFOLLOW` via `rustix`, and a realpath jail.
   - The `.ignore` NFA matcher.
   - The `ignore`, `nucleo` and `notify` crates.
5. **`terminal`** (~3k lines):
   - `portable-pty`.
   - Bounded history with a `vte`-based ground-state tracker.
   - The ack-windowed stream protocol and history files.
6. **`process`** (~600 lines):
   - `processRunner` limits.
   - Login-shell environment capture.
   - Stubs for the Linux pieces.
7. **VCS status broadcaster** (~800 lines): `notify` on `.git`, plus the backoff poll.

Suggested order: 1, then 2 (it carries most of the behaviour the recorded tests exercise), 3, 6, 5, 7, 4, with the PR boundary last. Total for this area is roughly 14–16k lines of Rust (**inferred**).

## Open questions

- How `ProjectStore`, `project/*`, `CheckpointStore` and `CheckpointRestoreSafety` persist and validate data. None were read.
- Which Core operations the recorded tests exercise, for example the review-diff range at lines 6335–7800.
- Whether fff-node can be linked as a Rust crate or must be rebuilt.
- Where koffi and the `diff` npm package are used on the server.
- Whether the client needs PR or forge RPCs at startup, which would block deferring them.
- The internals of `worktreeCheckoutCache`.
- How `SpawnWorker`, the rest of `NonBlockingSpawner`, and `externalLauncher` behave on macOS.

## Files read

### Fully

- `apps/server/src/vcs/VcsProcess.ts`
- `apps/server/src/processRunner.ts`
- `apps/server/src/vcs/VcsDriver.ts`
- `apps/server/src/vcs/GitVcsDriver.ts`, lines 355–3027 (the whole checkpoint implementation and the VcsDriver shape)
- `apps/server/src/orchestration-v2/CheckpointService.ts`
- `apps/server/src/orchestration-v2/CheckpointCaptureService.ts`
- `apps/server/src/orchestration-v2/CheckpointRollbackService.ts`
- `apps/server/src/checkpointing/CheckpointDiffQuery.ts`
- `apps/server/src/checkpointing/Diffs.ts`
- `apps/server/src/vcs/worktreeRemoval.ts`
- `apps/server/src/worktreesDirectory.ts`
- `apps/server/src/noCopyOnWrite.ts`
- `apps/server/src/vcs/removeEmptyDirectory.ts`
- `apps/server/src/vcs/CheckoutCloner.ts`
- `apps/server/src/workspace/LayoutCommandApprovals.ts`
- `apps/server/src/workspace/workspaceLease.ts`
- `apps/server/src/terminal/OutputProtocol.ts`
- `apps/server/src/terminal/NodePtyAdapter.ts`
- `apps/server/src/process/providerProcesses.ts`
- `apps/server/src/process/launchedChild.ts`
- `apps/server/src/process/ProcessLauncher.ts`
- Docs: `terminal.md`, `multi-repo-projects.md`, `source-control.md`, `diffs.md`, `project-settings.md`, `t3-json.md`, and the checkpoint section of `01_architecture.md`

### Partially

- `apps/server/src/vcs/GitVcsDriverCore.ts` (10,114 lines). Read:
  - 1–100
  - 1241–1840
  - 2117–2195
  - 4404–4853
  - a grep pass over 4900–5760
  - 8713–9222
- `apps/server/src/vcs/checkpointCaptureIndex.ts`: first 140 lines.
- `apps/server/src/vcs/worktreeCheckoutCache.ts`: header only.
- `apps/server/src/storageCleanup.ts`: 955–1044 and 2170–2320.
- `apps/server/src/workspace/TaskFolders.ts`: 1–1103.
- `apps/server/src/terminal/Manager.ts`: 100–440, 700–900, 1151–1450, 1860–2135, 2690–2790, 4300–4420.
- `apps/server/src/process/agentScope.ts`: first 130 lines.
- `apps/server/src/process/NonBlockingSpawner.ts`: first 60 lines.
- `apps/server/src/os-jank.ts`: first 200 lines.
- `packages/shared/src/shell.ts`: the environment-capture and launchctl functions named above.
- `apps/server/src/VcsStatusBroadcaster.ts`: constants and 1195–1340.
- `apps/server/src/watchDirectoryReplacements.ts`: first 60 lines.
- `apps/server/src/workspace/WorkspaceSearchIndex.ts`: 1–140, 920–950, 1100–1150, 1785–1870.
- `apps/server/src/GitManager.ts`: 1030–1080 and 3490–3540.
- `apps/server/src/workspace/WorkspaceFileSystem.ts`: 1–160 plus a grep.
- `apps/server/src/workspace/WorkspaceEntries.ts`, `WorkspacePaths.ts`, `KnownWorkspaces.ts`: interfaces and constants only.
- `apps/server/src/workspace/IgnorePatterns.ts`: header only.
- `native/resource-monitor/src/main.rs`: head only.

### Not read

- `apps/server/src/project/*`
- `apps/server/src/pullRequest/*`
- `apps/server/src/sourceControl/*`
- `packages/source-control-core`
- `packages/source-control-github`
- `orchestration-v2/ProjectStore.ts`
- `CheckpointStore.ts`
- `CheckpointRestoreSafety.ts`
- `git/GitWorkflowService.ts`
- `restoreMissingWorktree.ts`
- `SpawnWorker.ts`
- `externalLauncher.ts`
- `GitVcsDriverCore.ts` outside the ranges listed above, including the review-diff code at 6335–7800
