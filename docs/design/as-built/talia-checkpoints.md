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
- `repositories.rs`: the other repositories a thread reaches (`dyn
  ThreadRepositories` of `talia-vcs`: tracked folders, submodules, the worktrees
  of a task folder). Each has a scope of its own with `repositoryPath`; a folder
  around it leaves it out, but not a declared submodule. At the start of a turn a
  clean one is only noted, one with uncommitted work is captured; at the end only
  those the turn changed get checkpoints. `repository_diffs.rs` gives their patches
  as `repositories` of a turn's diff.
- `undo.rs`: a rewind with files takes the thread's own folder back, with its
  submodules, and in a task folder every other repository that a discarded turn
  changed and that has a checkpoint from before (`rewind_checkpoint`; upstream's
  `repositoryRewindCheckpoint`). All go back or none, see below. The others that a
  discarded turn changed, or can have changed because its snapshot failed, stay and
  are named in `rollbackUnrestored`: one without a snapshot from before, one that
  the thread does not reach any more, and all in a plain project. A repository that
  no discarded turn changed is not touched. Upstream restores it as well when it has
  a checkpoint, and somebody's own work in it since is gone (recorded:
  `undo_to_run_2_in_a_linked_folder`). `leases.rs` of `talia-vcs` keeps all the
  checkouts free meanwhile, also those made in the folder later.
  Whether a rewind is accepted is as upstream. A project folder that is only linked
  has no checkpoint of its own; there the conversation alone goes back.
  How such a repository was before the discarded turns can be in no snapshot but
  theirs: it came later, with uncommitted work in it. Before their refs go, that one
  is kept as `…/ordinal/<the turn that stays>`, if there is none. No record names it.
  Every ref of a later turn goes, also one that an undo which was stopped left.
- An undo that is done leaves the mark `…/pre-rewind-done-<request>`, one per folder,
  until the next one is done. The server can stop before the effect has ended, which
  then runs again after the person has worked in the folder: with the mark the files
  stay, and when the undo is recorded too, only the refs are cleaned up. The marks
  are written after the last folder is back, so one of them stands for all. A server
  that stopped between two marks writes the others when the effect runs again, and
  drops the snapshots.
  The mark is in the repository and outlives the worktree. An undo that makes a
  checkout anew (`MissingWorktree::is_own_made_again`, `forget_others`) first renames
  its mark (`-done-`, or `-begun-` if there is none) to `pre-rewind-again-<request>`, or the files would not be put back: then
  only that folder goes back a second time, and the others keep what was done in them
  since. It does so before it makes the checkout, because after a kill in between
  nobody could tell. In a checkout that was there all along the mark counts.
- The order is upstream's: the worktree is made again, then who else uses it is
  looked up, then which repositories there are (that is read from the folder), then
  the agent goes back, then the files.
- An undo is refused before anything is touched when something that no snapshot has
  stands where the checkpoint has a file: ignored files, or another repository
  (`check_room` in `talia-git`). Upstream deletes it without a word.
- Repositories that somebody checked out in a task folder later
  (`checkedOutSince`) count like the others from the start of the next turn on.
  One that came during a turn is recorded without a baseline, so an undo names it.
  Upstream does so only when the turn left uncommitted work in it; talia also when
  it was clean or committed, when a steered turn starts again (upstream then takes the middle of
  the turn for its start), and when the repository was removed again later. What
  was there at the start is known in memory only: after a restart in the middle of
  that turn talia is as upstream. One that a turn removed gets a `missing`
  checkpoint of that turn, so an undo names it too.
- `Isolation` (`isolation.rs`): files go back only in a worktree where no other
  thread works. Side chats that only answered and tasks that ended do not count.

What an undo cannot lose, stricter than upstream (`restore.rs`, `saved.rs`, `rollback.rs`,
`talia-git/src/checkpoints/restore.rs`; `tests/it/restore.rs`):

- Several folders (`restore_all`): every one is saved before the first is touched.
  When one fails, or the undo is cancelled, all are put back, and the message names
  the repository. One that cannot be put back does not keep the others from it. The
  locks are taken in the order of the paths, each once. A repository whose checkpoint
  ref is gone is not among them: it stays and is named, and the others go back
  (upstream refuses every undo then).
- `pre-rewind-begun-<request>` names the snapshot of the first attempt, in submodules
  too, until the undo is done or put back. Who finds it knows that the server was
  stopped in the middle, once or more often. Every file is then as in that snapshot or
  as in the checkpoint, or the start of one of them, which git had not finished. If one
  is neither, somebody changed it since, and the undo that the server repeats is
  refused with the names from all folders (`ChangedSince`): the next one discards them
  all. `pre-rewind-ignored-<request>` has what git ignored then: with the old
  `.gitignore` back git sees such files, and they are nobody's work. A folder without
  the mark, when another has it, was not looked at yet, so nobody knows what changed
  there: refused too. The folders then stay half restored and the snapshots stay. The
  person can confirm the undo once more, which goes on: it saves everything as it is
  then.
- Nobody holds back an editor or a terminal during the undo. So each folder is saved
  a second time (`…-now`) just before git writes in it. If a file is not as in the
  snapshot, the others are put back and the undo is refused with the names
  (`ChangedDuring`). A folder is also looked at before it is put back: files that are
  neither as before nor as in the checkpoint are left (`…-back` is the snapshot with
  them in it), the snapshot stays, and the message names both. A file that somebody
  only deleted does not count, as nothing is lost with it.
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
- When putting back fails too, or somebody changed files meanwhile or since, the
  engine does not try again (`is_final`): another try would take the folder as it is
  for the state before the undo, and discard that. The person is told the ref that has
  the files. Not when nothing changed at all, as with a locked index.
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
- Settings lists the folders that were set aside among the unused ones, in words of its own (`talia-vcs/src/unused.rs`).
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
happen to them is stated by the test, because upstream's recorder has none. The
`undo_*` cases of `cases.mjs` run upstream's `CheckpointRollbackService` on real
repositories of a task folder and compare what is on disk before the refs of the
discarded turns go; `rollback/repositories.rs` has the whole effect.
`talia-server`'s `a_rewind_with_and_without_the_files` goes through the whole server
with the scripted `claude`.

## Missing

- A plain worktree's tracked folders are neither captured nor taken back, and
  its submodules go back with it without a word when one fails: as upstream.
- A server that is killed while an undo changes the files does not put them back when
  it starts: it finishes the undo, or refuses (`ChangedSince`, above).
- What somebody writes between the second look at a folder and git's write there (one
  `git restore`) is lost with an undo that succeeds, and is in no snapshot.
- What somebody changes after a server was killed while it saved the first folder is
  discarded by the repeated undo: no mark says yet that it began.
- What somebody writes in a file that git ignored before the undo, and that the undo
  makes visible, goes with it: no snapshot has it and nothing compares it.
- The crate makes its own `GitDriver`, so the limit of concurrent git commands
  holds per crate, not for the server.

## Folders that take minutes to stage

`staging.rs` (`CheckpointService.prepareObjects`). When the `git add` of a turn's
capture hits its 30 seconds, that turn has no checkpoint, but git stages the folder
once more in the background, with five minutes, and keeps the objects
(`GitDriver::prepare_objects`): the next capture finds them and is done in time. It
writes no tree, index or ref, as files can change meanwhile. As upstream: one per
folder and two at once, no baseline meanwhile, and not again until a capture there
has succeeded (a folder in which hashing alone takes too long gains nothing).
Baselines and submodules start none.

It holds no lock and no lease, so captures, undos and the person's git go on beside
it. It ends with the server, and before a person's removal of the worktree looks
for programs in it (`CheckpointScopes::leave_folder`; without that the removal
would be refused, as git runs there). Upstream has neither: it removes the folder
under git. The storage cleanup does not end it but keeps the folder until it comes
by again.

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
- After a rewind that failed and could not be undone, upstream lets the next one
  that fails put the folder back to how it was before the first, also when
  somebody worked in it since. talia never does: each attempt has a snapshot of its
  own.
- A rollback puts back contents, not what was staged, also when it fails.
