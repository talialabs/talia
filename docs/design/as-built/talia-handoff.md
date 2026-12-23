# talia-handoff

Moving a thread to a linked environment: "continue this on my other machine".
Upstream: `peer/handoff/{ThreadHandoff,HandoffGit,HandoffImport,HandoffScratch}.ts`
and the receiving tools in `mcp/toolkits/{project,attachment,thread}`.

## What exists

- RPCs `threadHandoff.options`, `start`, `cancel`, `adopt`; the server announces
  `threadImport` and `threadHandoffBlocked`.
- Tools (in `talia-mcp`, `tools/handoff.rs`): `t3_thread_handoff` for an agent's
  own thread; `t3_thread_import`, `t3_attachment_prepare_upload` and
  `t3_attachment_discard` for the other server.
- The sending side (`source.rs`, `depart.rs`, `follow.rs`): the states
  `pending`, `departing`, `departed`, `failed`; a move waits for the thread and
  its subagents to be idle and goes on after a restart.
- The receiving side (`receive.rs`): one import per source thread and handoff id,
  so asking twice makes one thread.
- A Git checkout (`git/`): `pack.rs` makes one bundle of the commits the other
  side's remote may lack, the staged version and the working tree, in a private
  index. `apply.rs` checks every commit and ref the bundle names, moves branches
  forward only, checks out into a new worktree, and takes it all back when a
  later step fails or the server is asked to stop (the sender then asks again).
  The worktree is locked (`t3-create-handoff`) while it is filled. Its folder
  is chosen and added under one lock for all arrivals, so two that come
  together take a folder each; the same move sent twice waits for itself.
  Only what was there when the folder was chosen is called cut off and named
  with a command: what comes later is a restore making a worktree there.
  A kill takes nothing back: the half worktree stays and holds the branch, and
  the move sent again arrives beside it, detached, in `<name>-<handoff>` (tried).
  After a second kill there too it is refused, as upstream; the sentence then
  also names an unfinished folder and the command that removes it. One cut off
  after git wrote the index (submodules, the staged version, LFS) has an index
  and our lock: the sentence names it by that lock, with the same command.
  `lfs.rs` requires changed Git LFS files to be on the remote.
- Submodules: `modules.rs` refuses to pack one that is uncommitted, unpushed,
  undeclared or staged apart from its checkout. `checkout_modules.rs` checks
  every declared name, path and address before a branch is touched, then clones
  into the new worktree's own Git directory, as the receiver's
  `worktreeSubmodules` setting or `t3.json` says (`talia-git` exports
  `project_submodules` for that). A link below full access brings no new
  address. It clones from the Git directory, so that a relative program in the
  receiver's own configuration (`core.sshCommand=./tool`) finds nothing that
  was sent; upstream clones from the worktree.
- No hook, filter or `core.fsmonitor` of the receiving repository or of a
  submodule cloned for it runs during an import: a relative one would run a file that was sent. Upstream switches off
  hooks and the LFS filter only. Later Git commands in the new worktree run the
  receiver's own configuration, as on any checkout.
- So files under any other filter (git-crypt, say) arrive as Git stores them
  (`filters.rs`). The last imported message, right above "Thread moved from",
  names at most five, their number and how to get them back: the app shows a
  move no other text of the receiver's. A filter set up there without a way
  back (no `smudge` or `cat`, no `process`) is not mentioned. To Git such a
  file is unchanged: the index holds what is in the folder, and its time is ten
  seconds older than the index, so Git does not run the filter on it. So a
  change to such a file shows as staged, and deleting it and
  `git checkout -- <file>` gives the changed file. The list `talia-as-stored`
  in the worktree's Git directory (`talia-git`, `as_stored.rs`) knows them by
  the object of their bytes, so also under a new name. Packing the thread again
  and a commit of everything from the panel leave them out of `git add`, whose
  filter may even fail on them, and put in the very object that came. That is
  for the files `git add` would take (in the index, or not ignored; not behind a
  link), with the mode they have now. So `git rm --cached`, `chmod` and a rename
  stay done. A commit of chosen files that would filter one twice is refused,
  and so is one that has a new name under another filter. A file checked out
  again or changed is one like any other. A file that is staged in a third
  version is refused on arrival, which takes the whole move back, also where the
  filter is not set up; upstream moves it.
- Further repositories of the project, when the thread moves from the project's
  own folder: `talia_vcs::every_project_folder`, the scan that the settings use
  (`scan.rs`), without its limit of 128. One with uncommitted changes refuses
  the move by its name, before anything is packed. A place that the scan cannot
  look at (other than missing, or closed to this user) refuses it too, and so
  does a folder with a `.git`, folder or file, that Git cannot read; upstream
  passes over both. A bare repository has no files and passes. A folder that
  someone added and that cannot be looked at refuses the move, as upstream.
- Private work stays private there. The sender asks of each branch that travels: the thread's and
  those of the subagents' checkouts. A `talia-private` note (see `talia-git.md`) or one that
  follows or `pushRemote`s to a private remote says it; where the settings are silent and the
  repository has a private remote or a note, the branch gets the look a push would, against the
  move's public remote, which also finds what git itself made from private work. Each such branch
  is named by a ref in the bundle
  (`refs/t3code/handoff/<id>/private/<owner>/<name>.private/<branch as it arrives>`), because
  upstream refuses an unknown argument, and passes over a ref it does not fetch
  (`tests/upstream/private-ref.mjs` runs its receiver on such refs; no expectations are
  committed). The receiver notes only the branches it was asked to make, before they have the
  commits. A ref it cannot read notes the thread's branch as `unknown/unknown.private`, and the
  thread says so. Upstream in the middle of two moves drops the refs, and a detached checkout has
  no branch to note.
- A folder without a project (`scratch.rs`): a tar of what it does not ignore.
  Unpacking writes nothing outside the new folder. Files keep their dates,
  recorded from upstream (`tests/upstream/scratch.mjs`); folders do too between
  talia servers (upstream's archive dates none).
- A refusal of the other machine that cannot be written here is written by the
  half-minute sweep, without asking again (`depart_tests.rs`). Upstream asks
  again, which as a confirm can leave the thread "moving".

The crates it connects are behind ports in `talia-kernel` (`moves.rs`).

## Proof

- `tests/upstream/record.sh` records whole moves between two upstream servers
  (project root, worktree, no project, asked by the agent, refusals) with every
  call between them, both sides' events and the files. `--against A B` plays the
  same with talia: talia → upstream, upstream → talia and talia → talia give no
  difference. It needs Node; it is not part of `cargo test`.
- `git/tests.rs`: pack and apply with real Git: what arrives, what stays, a
  branch that would lose commits, a bundle that lies, a failed checkout,
  conflicts, a stop in the middle and the retry, a filter and an fsmonitor that
  must not run. `git/tests/filters.rs` moves files under a filter there and
  back, `git/tests/further.rs` has a further repository of every shape. The
  folders themselves are compared with upstream's own scan in `talia-vcs`
  (`tests/upstream/project-folders.sh`). `git/tests/submodules.rs` moves submodules as upstream's
  `HandoffGit.test.ts` does, with its messages.
- The walk step "a thread moved to another machine" moves a thread from its
  menu between two talia servers, in both looks of the app, after a refusal for
  a further repository, and reads the message about a file under a filter. Upstream's scenario
  `handoff-picks-project-on-linked-machine` passes.

## Missing or different

- Submodules are not compared by running upstream's code, and no walk step
  moves one. Git refuses to clone a submodule from a folder unless the user's
  configuration allows `protocol.file`, as with upstream.
- As upstream, some repositories in the project's folder are not looked at: one
  three levels down that no `.code-workspace` file names, and a linked worktree
  that Git ignores and nobody added to the project (it follows its own
  repository). A submodule is checked with the repository it is in. Commits
  that are not pushed stay without a word, as upstream.
- The repositories of a task folder are checked too; no test does.
- Git run by hand can still filter a file twice that is as Git stores it:
  `git commit <file>`, or `git add` after its time changed, a rename or
  `git reset`. The message says not to.
- Checkpoints (`talia-git`, `checkpoints/capture.rs`) do not know the list. They
  hold such a file filtered twice once Git reads it again, which a rewind undoes
  when the filter works both ways. With a `required` filter that fails on what
  it has filtered before, the capture fails and that turn cannot be rewound.
- An empty file with a new name goes through its filter: its bytes do not say
  where it came from.
- Folders that only a `.code-workspace` file lists are passed over when they
  cannot be looked at, and so is one closed to this user, as upstream. The scan
  has no time limit: a dead mount holds the move up, and does not let it go on.
- Failures at each step of a move (a dropped connection, a restart, a full disk,
  a second request) are written after upstream but not compared with it.
- Different: a move from a worktree that git did not finish is refused
  (`talia_vcs::unfinished_worktree`), since what was not written would travel as
  deleted. A subagent's such checkout stays behind, with that reason.
- The walk moves from the project's folder only.
- `recentMessageLimit` is not built in `talia-reads`: the whole conversation is
  read and the newest 2000 messages are kept.
- Beside a private remote, a public remote that is not called `origin`: public
  work arrives noted as private, and its push there is refused until
  `pushRemote` is set.

## Surprises

- `git rev-parse --git-path index` answers with `GIT_INDEX_FILE` when that is
  set: the user's index has to be asked for first.
- The order of the fields in a call between servers is the schema's, not the
  order they are written in the code.
- The advertised schema of `t3_attachment_prepare_upload` merges its two
  variants, so a check against it refuses a file's MIME type.
- The sender does not trust an older receiver's refusal of a retried import: it
  asks again with an upload id that is not pending, and reads the thread there,
  before the move may fail here.
