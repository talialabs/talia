# talia-checkpoints

Snapshots of a thread's folder before and after each run: git refs, and the
records and the row the client shows. Upstream: `v2/CheckpointService.ts`,
`v2/CheckpointCaptureService.ts`. Git goes through `talia-git`.

## What exists

- `CheckpointsFeature`: provides `dyn CheckpointScopes` (root scope and baseline,
  called by `talia-run` before a turn) and handles the effect
  `checkpoint.capture`.
- `Checkpoints` (`service.rs`): one writer per folder, the 5 seconds a turn waits
  for its baseline, no further attempts after two captures in a row that ran out
  of time.
- `CaptureEffect` (`capture.rs`): reads the run, takes the snapshot, reads the
  run again under the thread's lock and commits everything as one command
  `command:effect:checkpoint.capture:<run>`. A Stop that came after the agent's
  end becomes the run's end here. Then it tells the parent of a delegated task,
  if `DelegationHooks` exists.
- `Refreshes` (`refresh.rs`): what `RunFinalizationService` reads again after a
  capture, also one with nothing to do. The file index (`FileIndex`) and the git
  status (`VcsStatusRefresh`) of the run's folder, then the project's repository
  if none is known (`ProjectFolders::find_repository`) and, if the thread is on
  the branch checked out there, not the default one, and no newer run works, its
  pull request. Tracked repositories the run has a checkpoint of get their status
  read. In the background, ended by the feature's stop hook. Where upstream
  interrupts a lookup for a newer one, the newer one here waits for it: a dropped
  git or forge read could leave a half-done cache. Proved against upstream
  (`tests/upstream/after-run.sh`).
- `Diffs` (`diff.rs`): `orchestration.getTurnDiff` and
  `orchestration.getFullThreadDiff` (`checkpointing/CheckpointDiffQuery.ts`): the patch
  between two turns, without the files that only a pull or a rebase brought in.
- `RollbackCommands` (`request.rs`): `checkpoint.rollback` checks and records the
  request, `checkpoint.rollback.fail` records why it was given up.
- `RollbackEffect` (`rollback.rs`): `provider-thread.rollback`. First the agent's
  conversation, then the files (`restore.rs`), then, under the thread's lock and
  from records read again (`rewind.rs`), the events; the refs of discarded
  checkpoints go last. Only the last attempt tells the client.
  With files it first reserves the folder (`FolderLeases::undo` of the kernel,
  `talia-vcs`) until everything is recorded: no turn starts in it, above it or
  below it, so nobody comes to it after `Isolation` looked. A rewind of the
  conversation alone reserves only the folder itself.
- `Isolation` (`isolation.rs`): files go back only in a worktree where no other
  thread works. Side chats that only answered and tasks that ended do not count.

What an undo cannot lose, stricter than upstream (`restore.rs`, `rollback.rs`,
`talia-git/src/checkpoints/restore.rs`; `tests/it/restore.rs`):

- Before each attempt the folder is saved as `pre-rewind`, and put back from
  there when the attempt fails or is cancelled. If a `pre-rewind` is there
  already, an earlier undo could not put it back or the server ended; it stays,
  and this attempt saves to `pre-rewind-2` and so on. Upstream puts the old one
  back and deletes it, with everything since. The log names a snapshot that
  stayed, for finding it by hand. All go when an undo succeeds, as upstream: they
  are found by the beginning of their names, which `talia_git::pre_rewind_ref` gives.
- What the snapshot cannot hold is not lost with a failed undo either. Files of the
  checkpoint that git ignores by now are saved too. Files that git ignores now, but
  not once an ignore file is back as it was (`RestoredFiles::exposed`), stay until
  nothing can fail any more, and then go, as upstream has it. When git cannot read
  a file, there is no undo: `git clean` would delete it.
- An undo is done once per request. `pre-rewind-done-<request>` is there from when
  the files are back until that is recorded, so an effect that runs again after the
  server stopped leaves what the person did in between.
- The person is told which submodule failed, or that the files could not be saved,
  with git's own words (`ExitError::said`, which no log has).
- When putting back fails too, the undo is not tried again: another try would take
  the half restored folder for the person's work. The person is told the ref that
  has it. Not when nothing changed at all, as with a locked index.
- A submodule that fails makes the undo fail, and all of it is put back. Upstream
  says nothing and deletes the snapshot. `GitDriver::save_files` says which
  submodules it saved, also those that only the checkpoint has (a turn deleted
  `.gitmodules`); another one is not touched, and the undo fails. The user's
  `submodule.recurse` is off for these commands.
- A worktree that is gone is checked out again before the agent goes back
  (`WorktreeRestore::make_again_for_undo`, `talia-vcs/src/undo.rs`), as upstream.
  If a failed removal left files there but no checkout, that folder is moved to
  `.replaced-<worktree>-<random>/folder` beside it. It goes back if the agent does
  not come; else what the new checkout lacks is moved there, and the rest is
  deleted once the files are back. Upstream deletes the rest before that.
- If such an undo fails in between, or the server is killed in it, the folder stays
  aside and the log says where. The next undo that puts files back for the same
  thread (the file `thread` has its id) takes up all of them, the newest first; so
  does the same undo when the server repeats it. A file `merged` says that what
  the checkout lacked is there: then the folder is only dropped, as files that the
  undo deleted would come back with it. A worktree that is made anew also makes
  the undo put the files back again, whatever ref says that it did.
- Two things in there are never deleted by the server: `kept`, the rest of the
  folder when a file in it that git ignores differs from the one in the worktree
  (an `.env` that a hook wrote anew), and `changed`, a new checkout that had to
  give way with somebody's work in it.
- No page lists the folders that were set aside; only the log names them.
- Three things there are not right yet, all rare. When a folder could not be merged
  completely and a later undo completes that, files that the first undo deleted can
  come back. A new checkout that gives way is deleted even if a hook of the
  repository made files in it that git ignores. A folder that a build before
  2026-12-23 set aside has no file `thread`, so no undo takes it up; it stays.
- The files go back in a task of its own, which keeps the folder reserved. The
  engine drops an effect 5 s after its thread was deleted, and git can take
  longer. A stopping server waits up to 10 s for it.

What goes wrong with git is a checkpoint with the status `error` or `missing`,
not a failed effect: the effect fails only when its run is missing or not over,
or when the database does.

## Proof

`tests/upstream/record.sh` runs upstream's own services on the folders of
`cases.mjs` and writes `expected/`: per step the stored records it found, the
command it committed, and the refs, trees, index and files of the folder. The
`diffs_*` cases then ask for patches; long ones are kept as length and hash.
`tests/it/upstream.rs` does the same steps in Rust and compares all of it.
`tests/it/races.rs` has what the recorder cannot do: other commands while git
works, cancellation, a git that hangs.

Rollback: `tests/upstream/rollback/record.sh` (over two minutes) lets upstream's
orchestrator and effect worker decide and execute the cases of `decide.mjs` and
`execute.mjs` through `tools/upstream-decide`; `tests/it/rollback/` compares every
file there. The refs and files are real in the `execute` cases, and what should
happen to them is stated by the test, because upstream's recorder has none.
`talia-server`'s `a_rewind_with_and_without_the_files` goes through the whole server
with the scripted `claude`.

## Missing

- An ignored folder in the place of a file of the checkpoint (or an ignored file in
  the place of a folder) is replaced by an undo, and is lost when that undo fails.
- A server that is killed in the middle of an undo does it again when it starts,
  with what was done in between; the snapshots of both stay until it succeeds, and
  then go.

- **Further repositories of a thread** (tracked folders and submodules:
  `repositoryScopes`, `nestedScopePaths`, `captureRepository`). Only the thread's
  own folder is captured and compared; a diff's `repositories` is never there. It needs `dyn ThreadFolders`, which nothing provides yet.
- For rollback also:
  - Task folders and tracked repositories, with `rollbackUnrestored`.
- Objects staged before a timeout are not reused by the next capture; `talia-git`
  has no such option. Costs time only.
- The crate makes its own `GitDriver`, so the limit of concurrent git commands
  holds per crate, not for the server.

## Made ready ahead

`prepare_project_checkpoint` (`CheckpointStore.prepareProjectCheckpoint`): while
a person types, `server.refreshProviders` asks for it, only for the folder of a
project that is not deleted (not a thread's worktree, as upstream), one at a
time, three seconds at most. No capture waits for it.

## What surprised

- The baseline is written to git when a run starts but recorded only by the
  capture at its end, with the run's request time and that run's node.
- The capture fills a baseline that is `missing` again and again: a folder
  without git gets a record for ordinal 0 with every run.
- `run.updated` leaves `delegatedCompletion` out on purpose: the stored value can
  be newer, and an absent field keeps it.
- Renamed files are listed under their new name with the kind `modified`, like
  every other file.
- A rewind to the start gives Claude's thread a new native id without a
  transcript, so the next turn fails to resume it, warns, and opens one more
  session. Upstream does the same.
- A rollback puts back contents, not what was staged, also when it fails.
