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
  hooks and the LFS filter only. So files of any other filter (git-crypt, say)
  arrive as Git stores them until the user checks them out again. Later Git
  commands in the new worktree run the receiver's own configuration, as on any
  checkout.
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
  must not run. `git/tests/submodules.rs` moves submodules as upstream's
  `HandoffGit.test.ts` does, with its messages.
- The walk step "a thread moved to another machine" moves a thread from its
  menu between two talia servers, in both looks of the app. Upstream's scenario
  `handoff-picks-project-on-linked-machine` passes.

## Missing or different

- Submodules are not compared by running upstream's code, and no walk step
  moves one. Git refuses to clone a submodule from a folder unless the user's
  configuration allows `protocol.file`, as with upstream.
- Separate repositories of a task folder, or else of a move from the project's
  own folder, are checked for uncommitted work, as upstream. Found inside the
  project are only direct children with a `.git` directory and those the
  project lists; upstream scans deeper and honours `t3.json`. No test.
- Failures at each step of a move (a dropped connection, a restart, a full disk,
  a second request) are written after upstream but not compared with it.
- The walk moves from the project's folder only.
- `recentMessageLimit` is not built in `talia-reads`: the whole conversation is
  read and the newest 2000 messages are kept.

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
