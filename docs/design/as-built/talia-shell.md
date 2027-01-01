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
  upstream's functions, `tests/it/identities.rs` compares. While a subscriber
  follows, lookups gather for 25 ms and rows for 50 ms, each on their own, and
  what is ready first is sent first, as `ws.ts` merges its two streams: the
  lookup of a new project's repository comes before or after its
  `project.updated` by how long it took.
- `ShellReader` for other crates: `thread_shell(id)`, `thread_snapshot()`.
- Rows are read with upstream's own SQL (`src/sql/`), which
  `upstream/make-fixtures.mjs` captures from upstream's projection store while it
  records the expectations. A new pin means running that script again.
- A row is a `serde_json::Map` that is moved, not copied, on its way out; what a
  subscriber was last sent is kept as the row's compact JSON text and parsed only
  when it changes. A list of 3,000 rows takes about 400 ms of processor time to
  build and write (500 before), 377 rows about 65 ms (83). What is left is mostly
  SQLite running upstream's statements and decoding each thread's stored record.

- A whole list (the subscriber's, the archive, `thread_snapshot`) that is not
  there after 100 ms gets help from up to two more readers (`src/ahead.rs`): they read
  its threads from the end of the order, 32 at a time, and throw away what they
  read, so that the pages are in memory when the list gets there. The answer still
  comes from one reader and one snapshot of the database. Nothing is read twice
  with a small home or a list that is quick. One helper begins. After a
  part that took under 30 ms, without the wait for a reader, it looks at one from
  the middle of what is left and ends if that was quick too: then the threads are
  in memory. The newest threads alone do not say it, they are in memory more often
  than the rest. The second helper joins once a part was slow. In rehearsal 73 two
  began at once and each read five parts before it ended, which made a list in
  memory slower by a fifth (`large-home.md`): readers that work at the same time
  wait for each other at two locks, that of glibc's main pool of memory and one in
  the program, by all appearances SQLite's count of the memory it uses.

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

## A client that is slow or was away

- A subscriber keeps of an event only its number and thread, after the events that a
  subagent's row does not show are dropped, and a newer one takes the place of an
  older one (`Queue` in `stream.rs`). The rows are read when they are sent. So a
  client that takes long gets the newest row of each thread, 512 at a time, and its
  stream never fails for that. Upstream reads the rows first and gives up at 1,000 or
  8 MiB of them.
- A client that comes back gets the row of each thread and project that changed
  since: any number up to 1,000 events behind, further behind at most 50, else a
  snapshot. `GET /api/orchestration/shell?resumeFrom=` answers `{resumable: true}` by
  the same rule (`missed.rs`). Which ones changed is asked of the log, whose newest
  event of a thread is never deleted; no event is loaded, so there is no limit of
  bytes. With `eventLogId` the number has to be of this log (`talia-log`, `log_runs.rs`), else it gets a snapshot.
  Upstream loads the events up to 8 MiB, or asks a list in memory that a
  restart empties, so it sends a snapshot more often.
- When events were deleted, or more than 1,000 behind, a subagent's row is sent also
  when only its transcript changed.
- Project changes come from their own feed, which reads the log after a commit,
  so it can be behind the threads' (or ahead). The client ignores what is not
  newer than what it has, so an item that would come too late goes out as a fresh
  snapshot instead (`View::needs_snapshot`). Upstream has one feed and needs none.

## What is missing

- Awareness and pull request snapshots.
- `getWorktreeThreadIds` is in `talia-vcs`, beside the removal of worktrees.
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
