# talia-shell

The thread list: its rows, the snapshot, the stream that follows it and the listings.

## What exists

- `ShellFeature` serves `orchestration.subscribeShell`, `GET /api/orchestration/shell`,
  and `getArchivedShellSnapshot`, `getThreadFamily`, `getThreadTitles`,
  `getThreadLinkMetadata` and `getOlderSettledThreads`, each in the full and the
  compact form. It needs `Store`, `Env`, `dyn EventSink` and `dyn SessionCheck`,
  and takes `dyn ProjectShells` if somebody provides it.
- Repository identities (`src/identified.rs`): a snapshot holds what is known,
  the roots looked up since are sent as a marked snapshot of their projects
  alone, once per subscriber, and a resume sends those the client's
  `knownProjectIdentities` does not cover. `upstream/identities.mjs` records
  upstream's functions, `tests/it/identities.rs` compares.
- `ShellReader` for other crates: `thread_shell(id)`, `thread_snapshot()`.
- Rows are read with upstream's own SQL (`src/sql/`), which
  `upstream/make-fixtures.mjs` captures from upstream's projection store while it
  records the expectations. A new pin means running that script again.
- A row is a `serde_json::Map` that is moved, not copied, on its way out; what a
  subscriber was last sent is kept as the row's compact JSON text and parsed only
  when it changes. A list of 3,000 rows takes about 400 ms of processor time to
  build and write (500 before), 377 rows about 65 ms (83). What is left is mostly
  SQLite running upstream's statements and decoding each thread's stored record.

## What others have to do

- **`talia-projects` (T14):** implement `ProjectShells`, directly or through an
  adapter in `talia-server`. `list` gives `OrchestrationProjectShell`s in the order
  of upstream's `listShells`, with `repositoryIdentity`. `enriched` and
  `resolutions` say which folders have been looked up. `changes(after)` gives the
  project changes after that log sequence and never ends; a project that is gone
  has no shell. Without it the list has no projects.
- **`talia-auth`:** until something provides `SessionCheck`, a server with this
  feature does not start.

## Proof

`tests/fixtures/`: upstream's sink and projection store filled with made-up threads
in every state, and what upstream reads from it: all rows, the HTTP snapshot in
four forms, the listings, and the items a subscriber gets for eleven batches of
events with and without deltas and compact form.

## What is missing

- Resume by change log (`resumeFrom`). The route always sends a snapshot; the
  stream replays events for a gap of up to 1,000 of which none is deleted, and
  otherwise sends a snapshot.
- Awareness, pull request snapshots, and reading a forge URL out of a legacy
  `linkedPullRequest` (the stored repository is used).
- `getWorktreeThreadIds` is in `talia-vcs`, beside the removal of worktrees.
- Upstream's live stream replaces queued items by newer ones for a slow client.
  Here changes are only batched for 50 ms.
- The keys of the snapshot's objects are not in upstream's order (`projects`
  comes before `threads`, and a compact row's keys are moved about). Nothing reads
  the order, and the comparisons ignore it.
- Not compared with upstream: the error bodies, what a resume from a cursor
  sends, the refetch when a child of a trimmed-away thread wakes, project items
  in the stream, and a run against the web app.

## Surprises

- The snapshot's sequence counts project events; `getShellSnapshot` counts thread
  events only.
- Rows upstream writes for a thread can change nothing the client sees, and then
  nothing (or a bare `cursor`) is sent. The stream test ends every batch with a
  removed made-up project, so that "nothing" can be asserted without waiting.

## What the redesigned web app reads

- The archived threads carry `messageCount`.
