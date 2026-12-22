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
  later step fails. `lfs.rs` requires changed Git LFS files to be on the remote.
  No hook or filter of a repository runs for the other side's files.
- A folder without a project (`scratch.rs`): a tar of what it does not ignore.
  Unpacking writes nothing outside the new folder.

The crates it connects are behind ports in `talia-kernel` (`moves.rs`).

## Proof

- `tests/upstream/record.sh` records whole moves between two upstream servers
  (project root, worktree, no project, asked by the agent, refusals) with every
  call between them, both sides' events and the files. `--against A B` plays the
  same with talia: talia → upstream, upstream → talia and talia → talia give no
  difference. It needs Node; it is not part of `cargo test`.
- `git/tests.rs`: pack and apply with real Git: what arrives, what stays, a
  branch that would lose commits, a bundle that lies, a failed checkout,
  conflicts.

## Missing or different

- Submodules: a tree with a gitlink is refused on both sides ("Moving a thread
  with submodules is not built yet."). Upstream moves them.
- Separate repositories: those of a task folder are checked for uncommitted
  work, as upstream. Folders a project tracks (added, or found inside its root)
  are not: upstream refuses a move from the project root when one is dirty,
  talia moves and that work stays where it is. The task-folder check has no test.
- Failures at each step of a move (a dropped connection, a restart, a full disk,
  a second request) are written after upstream but not compared with it.
- The web app's dialogs have no walk step.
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
