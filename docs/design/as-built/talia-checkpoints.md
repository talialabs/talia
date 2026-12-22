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
- `Refreshes` (`refresh.rs`): after a capture, also one with nothing to do, asks
  `dyn VcsStatusRefresh` (`talia-vcs`) for the folder's git status. In the
  background, ended by the feature's stop hook.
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
  below it, so nobody comes to it after `Isolation` looked.
- `repositories.rs`: the other repositories a thread reaches (`dyn
  ThreadRepositories` of `talia-vcs`: tracked folders, submodules, the worktrees
  of a task folder). Each has a scope of its own with `repositoryPath`; a folder
  around it leaves it out, but not a declared submodule. At the start of a turn a
  clean one is only noted, one with uncommitted work is captured; at the end only
  those the turn changed get checkpoints. `repository_diffs.rs` gives their patches
  as `repositories` of a turn's diff.
- `undo.rs`: in a task folder a rewind with files takes the repositories back
  too, each to its checkpoint of that turn or to the baseline of the next turn
  that changed it. One that a discarded turn changed without either stays as it is
  and is named in `rollbackUnrestored`. A project folder that is only linked has
  no checkpoint of its own; there the repositories alone go back.
- Repositories that somebody checked out in a task folder later
  (`checkedOutSince`) count like the others from the start of the next turn on.
  One that came during a turn has no snapshot from before: it goes back to the end
  of that turn, and an undo further back leaves it and names it. Upstream does so
  only when the turn left uncommitted work in it; talia also when it was clean or
  committed, when a steered turn starts again (upstream then takes the middle of
  the turn for its start), and when the repository was removed again later. What
  was there at the start is known in memory only: after a restart in the middle of
  that turn talia is as upstream.
- `Checkpoints::restore_all` (`restore.rs`): all folders or none. Each is captured
  under the ref `pre-rewind` before it changes; when one fails, all are put back,
  the last first. When that fails too, the ref stays, and the log names it.
- `Isolation` (`isolation.rs`): files go back only in a worktree where no other
  thread works. Side chats that only answered and tasks that ended do not count.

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
happen to them is stated by the test, because upstream's recorder has none. The
`undo_*` cases of `cases.mjs` run upstream's `CheckpointRollbackService` on real
repositories of a task folder and compare what is on disk before the refs of the
discarded turns go; `rollback/repositories.rs` has the whole effect.
`talia-server`'s `a_rewind_with_and_without_the_files` goes through the whole server
with the scripted `claude`.

## Missing

- A plain worktree's tracked folders are neither captured nor taken back, and
  its submodules go back with it without a word when one fails: as upstream.
- For rollback also:
  - **A removed worktree is not made again** (`restoreMissingWorktree`, shared with
    turn start). The rollback then fails before the agent goes back: no session
    opens in a folder that is gone.
- Of what upstream refreshes after a capture (`RunFinalizationService`): the
  file search's index, the pull request, the repository's identity after a first
  remote was added, and the status of tracked repositories.
- Objects staged before a timeout are not reused by the next capture; `talia-git`
  has no such option. Costs time only.
- The crate makes its own `GitDriver`, so the limit of concurrent git commands
  holds per crate, not for the server.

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
- After a rewind that failed and could not be undone, upstream lets the next one
  that fails put the folder back to how it was before the first, also when
  somebody worked in it since. talia does so only when the folder is as the first
  one left it (`pre-rewind-left`); else that work stays (`pre-rewind-since`), and
  so does the older snapshot.
- A rollback puts back contents, not what was staged, also when it fails.
