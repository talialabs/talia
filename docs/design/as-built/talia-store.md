# talia-store

talia's access to upstream's SQLite database, `<state-dir>/statev2.sqlite`.

## What exists

- `Store::open`: takes the ownership lock (`server-owner.sqlite`, the same
  lock upstream's server takes), copies a V1 `state.sqlite` when there is no
  `statev2.sqlite`, applies upstream's pragmas and runs the migrations.
- One writer thread. `write` runs a closure in `BEGIN IMMEDIATE`; `after_commit`
  hooks run on that thread in commit order; `savepoint` nests. Work runs in the
  order of the calls, even when its future is dropped. An error or a panic rolls
  back and the writer goes on.
- Four read-only connections, each closure in one snapshot.
- A checkpoint thread with upstream's thresholds, `reclaim_free_pages` (the
  server calls it every `RECLAIM_INTERVAL`), and `owns_database` (every
  `OWNER_WATCH_INTERVAL`; stop the server when false).
- `Query`, `FromRow` and `Json<T>`, a JSON column read and written by
  talia-json. The migrations write JSON through it too.
- `readable_search_text` and `cjk_search_pairs`: what `search_text` and
  `cjk_bigrams` must hold. Whoever writes messages has to set both, as
  upstream's `ProjectionStore` does; no trigger computes them.

## The rewrite of a database that cannot shrink

`Store::size`, `check_rewrite` and `rewrite`, all in `reclaim.rs`: for a database with `auto_vacuum` off, which
only an imported one has. On the writer's connection, so writes wait and reads go on: `VACUUM` into incremental
auto-vacuum (its copy in a temporary file, not in memory as other temporary tables), then the log truncated.

- Refused while an agent works (a run that is preparing, starting, running or waiting, or an effect of the outbox
  that is running), asked before the answer and again in the job: what an agent says meanwhile would wait in
  memory and be lost with the server. Upstream does not refuse: it stops the server, which ends the agents.
- The search indexes are filled again only if a message's row number changed. SQLite keeps those of a table that
  has an index, so it does not happen; filling them would be most of the wait (6.4 s against 0.7 s for `VACUUM`
  at 97 MB).
- It asks for upstream's room: 1.1 times the live pages, twice that where the temporary folder is on the same
  volume. The estimate leaves out how much the database file itself grows by pages that are only in the log.
- How long writes wait: 14 s for a database of 2.1 GB, nearly all of it in use (made up: 450,000 rows of 4 KB
  and 40,000 messages; SQLite optimized as in a release, 16 cores with other work on them).
- `VACUUM` is one transaction. A server killed halfway or a disk that fills leaves the database as it was, and
  the log is emptied again after a failure, so a full disk gets its room back.
- A stop waits for the whole rewrite. A second signal ends the server at once, which is safe for the file.
- A socket is answered while it runs: what a connection records is submitted, not waited for.

## The copy before migrating

With `Options::backup` set, as the server sets it, a database that exists and has
migrations pending is first copied to `statev2.sqlite.before-<first pending>` with
SQLite's backup in one step, mode 0600, under the ownership lock. It asks for one
and a half times the database's size, as `talia import` does, and fails the start
if that is not there. `talia import` does not set it: its copy is the app's own
database. Upstream's server makes no such copy; its service does, for an update.

Where the file system can share blocks (btrfs, XFS, APFS; asked by cloning a small file, on a Mac with `fclonefileat`, as `cp -c`
there copies in full without a word), the copy is a clone by
`cp`, made after the log is emptied and while a transaction keeps writers out; then
a tenth of the size free is enough, and at least 1 GiB. Not looked at: btrfs can
run out of room for metadata first (upstream reads that from sysfs); then the full
copy is tried.

`Store::copy_before_import` copies a running talia's database before an import writes into it, to
`statev2.sqlite.before-import-<time>`: as a clone on the writer's connection, a moment in which nobody writes, where blocks can
be shared (three tries, as a reader can keep the log from being emptied), else in full from a reader while the server goes on. It never writes over one that is there, and keeps the two newest and those that imports that were cut off name.

Two copies are kept, from before the last two updates. A version that fails after one
of several migrations is started again by systemd and copies again, so nothing is
removed before all migrations are through, and then the first copy of that run stays
and the later ones go, but for the last: when an update ended half way and another comes
weeks later, that is the one from before it. Which ones those are is written down as they are made
(`statev2.sqlite.update`), because neither the events in them (none may have been
written between two updates) nor their times (the clock may have been wrong) say it.

`put_back` is for `talia service update`: the copy at the migration from before takes
the place of the database, which stays as `statev2.sqlite.failed-update` (or `-2`,
…: none is written over). A database behind a link has its copies beside the file.
Under the ownership lock, and only when SQLite gives the database alone to it. The
database is there, whole, at each moment: it gets its second name first, then the
copy is renamed over the first.

## Migrations

`empty_at_head()` gives an empty database with all of them, in memory: `talia-import` compares the database of a
newer T3 Code with it.

All 173, with upstream's ledger rows. `upstream/gen-migrations.mjs` records the
statements from upstream's migrator; run it and the fixture scripts when the pin
moves. Upstream writes some in JavaScript:

| id | what it does | here |
|---|---|---|
| 55 | project rows become events | ported |
| 81 | `search_text` for quotes | ported |
| 133 | strips image bytes from tool results | ported |
| 134 | `search_text` for link labels | ported |
| 163 | CJK letter pairs | ported |
| 50 | linked pull requests of V1 threads (before 10-02) | ported |
| 64 | pull request links of V2 threads (10-18) | ported |
| 66 | times of swept settlements (before 09-05) | ported |

50, 64 and 66 are in `migrations/repairs.rs`. 50 and 64 keep the rule for pull
request addresses as it was when they were written, not the one of today.

## Ahead of the pin

`migrations/ahead.rs` makes two indexes of upstream's later migrations and one of its own, and drops one, without a row in the ledger:
the command index without the events that have no command (185, 18a057ef4) and the one that tells when a person or an
agent last wrote to a thread (186, 46297a77e). Taking the migrations themselves would need 174 to 184 before them,
since a ledger with a gap is refused, and would cost each user what a migration costs: a copy of the database first (one
and a half times its size has to be free), and no way back to an older talia without what was written since.

- Only what upstream's migration can run over later belongs there. So at a pin of 185 or later they run by themselves; a
  constant assertion then stops the build until the list is emptied. Tried with upstream's migrator of December 26,
  2026: it takes a database with them from 173 to 188, with the schema and ledger of a fresh one.
- An older talia opens the database as ever: the ledger ends at 173 and its queries work with both.
- A newer T3 Code's database is brought to the same schema on import (`talia-import`, `newer.rs`), because
  `empty_at_head()` has them.
- Only a new database has them from the start. In any other they are made once the server answers, at a moment when no
  agent works (asked at once, then every minute); until then the queries do without. SQLite makes an index in one step
  that other writes wait for, so the rows and the old index are read before it, in pieces and beside the writer; then it
  is asked again whether an agent works.
- An index is made in one transaction, which is given up after five seconds, for a slow disk. (SQLite cannot be
  interrupted while it drops the old index; then it is given up right after that.) The database keeps its old index then,
  as after a stop in the middle. That and one that cannot be made are a warning; the next start tries again.
- **The old index goes one start later.** 185 also drops `idx_orch_events_stream_sequence`. Every talia before
  0.1.0-rehearsal.40 names it in the search within a thread, as T3 Code does at the pin. So a start that has to make one
  of the two leaves it, and the first start that finds both drops it, also after the server answers and while no agent
  works. An update that fails goes back before the server was ready (`talia-service.md`), so never to a database without
  it, also for somebody who comes from a version long before.
- Going back by hand afterwards: 0.1.0-rehearsal.40 and later need nothing. In an older one everything opens and nothing
  is lost, but the search within a thread fails ("no such index"), and a reconnect looks for a thread's events among
  all. The last command of "How to go back" in `docs/running.md` makes the index again; a newer talia drops it again.
- **One is talia's own**, `talia_messages_counted_idx`: the thread and nothing else of each settled message of the user
  or an agent. The archive says how long each thread is, and without it that reads the row of every message. No
  migration of upstream makes it, so none removes it either: its name begins with `talia_` so that none can be in its
  way. It goes with its table where upstream makes that anew. A migration that takes `streaming` or `role` out of
  the messages would fail on it; whoever moves the pin over such a one drops it first. T3 Code and an older talia
  open the database with it and keep it up to date without knowing it.

Pages written for one made-up tool call (its node and item begin, print and end; 300 of them after 60,000 others,
345 MB, node's SQLite of the same version, the same rows after each):

| | pages | |
| --- | ---: | ---: |
| before | 108.1 | |
| only the columns that change (`talia-fold`) | 102.1 | -5.6 % |
| and the smaller command index | 98.4 | -9.0 % |
| and without `idx_orch_events_stream_sequence` | 90.3 | -16.5 % |

The time to make them, for 3.8 million made-up events and 150,000 messages, on a GitHub machine (4 cores), three runs each:

| size of the database | in the start | now: the start | now: beside the work | the longest wait of a write |
| --- | ---: | ---: | ---: | ---: |
| 1.4 GB | 3.0 to 3.7 s | under 0.1 s | 4.0 to 5.0 s | 0.9 s |
| 4.5 GB | 8.0 to 9.3 s | under 0.1 s | 9.7 to 10.8 s | 1.6 s |

No payload there is longer than 1,600 characters. A longer one lies in pages of its own, which neither index reads for an
event; for a message it is read. Not measured: a file larger than the memory, on a slow disk.

## Proof

`cargo test` compares with what upstream recorded: schema, ledger, every row and
the search index words, for a fresh database and for databases stopped at sixteen
earlier migrations with rows in them (`upstream/make-fixtures.mjs`), and the text
ports on about 3,500 inputs (`upstream/make-text-fixtures.mjs`).
`upstream/check-interop.mjs` needs Node: each side opens the other's files, and
upstream's real server and talia keep each other out.

Write throughput (release, 16 cores, load 10, `/tmp`, two inserts a
transaction): 8,500/s awaited one at a time, 12,400/s queued. There is no group
commit: a failed commit or a rollback SQLite makes by itself would take other
callers' work with it. 100 inserts in one transaction run at 128,000 rows/s, so
a caller with many rows should write them in one closure.

## Missing

- Upstream's periodic pruning of old events and of the effect outbox, and the
  offline `doctor`. They are domain work on top of this crate. The rewrite above
  prunes nothing first.
- Backups. Upstream's server makes none; its service launcher does on update.
- The other ways upstream detects a running server (runtime state of pre-lock
  servers, an installed boot service), and reading another machine's claim.
- Upstream reads ahead large databases before index migrations; a speed step only.

## Surprises

- The ledger table's name is quoted in the schema, and SQLite keeps the trailing
  whitespace of `CREATE` statements, so the statements are kept byte for byte.
- `node:sqlite` differs from a default SQLite: defensive mode on, double-quoted
  strings off. Both are set here. rusqlite's bundled SQLite (3.54.1, as Node's)
  lacks Node's math and percentile functions; no upstream query uses them.
- Migration 133 keeps an image block by object identity, not equality.
- `JSON.stringify` writes lone surrogates, which `serde_json` cannot read;
  talia-json can.
