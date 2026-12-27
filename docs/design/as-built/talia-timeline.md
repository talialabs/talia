# talia-timeline

One thread as a client reads it. Upstream: `ProjectionStore.ts` (reads),
`threadHistoryPaging.ts`, `WireProjection.ts`, `threadSnapshotBody.ts`.

## What exists

- `read.rs`, `records.rs`, `window.rs`, `visibility.rs`: the whole and the
  windowed reads of one thread, fork history included, and `thread_records`
  for the lists a caller names. The SQL is upstream's.
- `wire.rs`, `tool_output.rs`, `dedupe.rs`: what is cut before the wire, and
  the compact forms a client opts into.
- `bounded.rs`, `paging.rs`: the bounded projection, page selection, cursors.
- `response.rs`: `bounded_snapshot` and `full_snapshot`, the encoded items.
- `history.rs`: one page of the history before a cursor. As upstream it reads
  an index of the rows first (`records::history_index`): a stand-in for each
  item made from its columns, of a message also the three fields that say which
  it is, and in full only the few kinds a choice asks more of. The page's rows
  are then read in full (`records::hydrate`). Of the thread's own runs and
  attempts only those that hide rows are read. A stand-in's kind is only as true
  as a choice needs (a reasoning row stands in as a command): what chooses a
  page must not look further into a row than that before `hydrate`. What
  commands printed is most of a long thread's bytes, and reading it all from a
  disk that no longer had it cached took 1.5 s on a shared machine. A jump more
  than 1,000 rows up (`detach=1`) gets the page around its target alone
  (`readDetachedHistoryPage`). A page of a thread that is no fork indexes the
  rows from its cursor down alone (`history/window.rs`, upstream's
  `selectHistoryPageInWindow`): 1,002 of them, then twice as many, until the
  page stops by itself; the rows further down are counted by upstream's
  ordinal buckets and asked three questions. A fork, a jump and a cursor whose
  row is gone read the whole index, and the `/history` route keeps the last
  eight until a thread they came from has a new event (`history/cache.rs`).
  `history::tests` cuts the pages of made-up threads both ways. Upstream also
  takes the window for some forks' pages; talia reads those whole.
- `fold.rs`, `fold/`, `history/folding.rs`: finished work, or whole finished
  turns, behind its first row, whose `deferredWork` holds a cursor that opens it
  (see Folding).
- `detail.rs`: one item as it is when opened (`getTurnItem`): bodies bounded
  at 256 KiB, and the command of an old background notice found again.
- `transcript.rs`: the whole thread as a file for another one
  (`getThreadTranscript`), with upstream's two size checks.

`Item` is an `Arc`: `turnItems` and `visibleTurnItems` share one, which
omitting the local rows relies on, as upstream relies on object identity.

Compared with upstream through `talia-thread-stream`'s fixtures.

Old tool calls are deleted without an event (`talia-log`, `steps.rs`): `history/cache.rs` therefore also counts a
thread's items, and in a thread with the mark of a deletion a fold whose first row is gone opens with the rest of its
run. Without the mark such a row is an invalid cursor, as in the pin; upstream's later code answers so for any row. `expire.rs` says what a call keeps
without its output (`tests/upstream/expire.mjs` records upstream's); `getTurnItem` answers such a call with `null`,
which clients show as "Output is no longer available."

## Missing

- Search.
- Hydrating a migrated (V1) thread's transcript before the first read.

## Folding

Only for a client that asks. A linked environment is answered whole, as upstream (`talia-thread-stream.md`).

### To turn it off in a hurry

Two lines of `crates/talia-timeline/src/fold.rs`, and nothing else:

```rust
pub const FOLDING: bool = false;            // was true
!std::hint::black_box(FOLDING),             // in the test `folding_is_on`, was without the `!`
```

The tests of folds then pass without looking. Tried once, on 2026-12-23: the four
crates compile, the tests and clippy of `talia-timeline` and `talia-thread-stream`
pass, and all 1,214 requests and subscriptions of the recordings of folds get
byte for byte what the server before folds (`91aa1e498`) sent. One differs: the
imported messages up to the plan, which that server left out (fixed along with
folds, and not part of the switch).

An app that is open meanwhile loses nothing. A fold it still shows asks with its
old place and gets ordinary older pages, at most five in the recordings (958 old
places). For a fold of work it takes the rows it needs from them; for a fold of a
turn it reads the thread once more without folds, by itself. Seen in the unmodified
web app, with the server exchanged under two open pages.

### How it folds

- More than 150 rows of finished work of one run, attempt and stretch between two
  user messages fold. With turns, so do the replies, subagents and checkpoints
  that upstream's rules (`fold/replies.rs`) count as said on the way. Folds are
  planned at every read and stored nowhere.
- A snapshot's window folds work in upstream's SQL and plans turns here
  (`fold/window.rs`). Three things are asked otherwise than upstream, with the
  same rows kept (`folded_openings_keep_the_same_rows`): a thread without a run
  that can fold, and without a queued one, takes the whole form; `tail`, which
  finds how far down is enough, runs only when the window index says that it could
  find something; the runs that a stop keeps open are found in the fold index.
- A history page folds in memory. It needs every row of each run it folds, so
  its window goes on to the ends of the runs it touches. A folded page is of up to
  40 turns: the second window is sized by the turns in the first.
- A fork's folded page may take the window too, if the page ends in its own rows.
  Its cursor's `p` then counts from the fork's first row, and on the whole index
  from the thread's. `p` is read only where `o` is missing; `placeless` in
  `history/tests.rs` leaves it out of the comparison.
- Upstream folds work on `detach=1` even without `deferWork=1`; talia only when
  asked. The web app always sends both.
- `view=work` with a missing or wrong `throughEntryId` answers 500, as upstream.

Milliseconds of processor time in a made-up thread of 2,000 turns: later answers /
the first of a new connection with the file not in memory; KiB of the answer.
`what_folding_costs` measures it.

| rows a turn | asked | opening | older page | a fold opened | jump, index kept |
|---|---|---|---|---|---|
| 10 | whole | 9.7 / 23, 61 | 10 / 20, 238 | | 9 / 184, 118 |
| 10 | work | 9.7 / 24, 61 | 12 / 23, 238 | | 30 / 263, 118 |
| 10 | turns | 9.1 / 25, 61 | 12 / 22, 238 | | 34 / 265, 118 |
| 60 | whole | 18.9 / 39, 231 | 21 / 32, 492 | | 44 / 624, 243 |
| 60 | work | 18.9 / 41, 231 | 26 / 37, 492 | | 138 / 869, 243 |
| 60 | turns | 18.6 / 40, 231 | 27 / 40, 492 | | 184 / 891, 243 |
| 200 | whole | 17.9 / 40, 228 | 22 / 33, 496 | | not measured |
| 200 | work | 20.4 / 53, 41 | 40 / 90, 153 | 4 / 8, 74 | not measured |
| 200 | turns | 19.4 / 51, 23 | 58 / 117, 72 | 4 / 10, 74 | not measured |

With 200 rows a turn a folded page is of 40 turns and a whole one of two or three.
So folding is dearer than the whole form in two places: such a page, by 18 to 36
ms, and the opening of a thread whose turns fold, by 2 to 3 ms (11 to 13 the first
time), before the smaller answer is hashed, packed and sent.
A jump plans the folds of the whole thread at each request, kept index or not.

A known limit: each page of an opened fold reads the fold's whole range again
(`opened_near`), where upstream walks back 152 rows at a time. In one turn of 10,000
rows a page took 42 to 54 ms with folded work and 59 to 83 ms with folded turns, all
66 of them 1.5 and 3.9 s (`what_a_long_fold_costs`). Ordinary turns do not feel it.

### Threads imported from the old format

They never fold, in upstream neither: a converted row has no run, and only
messages are converted, no work. They open with 500 rows and go back in pages of up
to 1,000 rows; the app itself hides what was said on the way. Turns after the import
fold like any other. The same holds for a thread imported from an agent's own
session, also with its thoughts. Unlike a native row a converted one has

- no run, attempt, node or provider id: a thread has no run at all until it goes on;
- the id `migration:v1:turn-item:<message id>` and the places 1, 2, 3, … by time and
  then id, where a real run counts from a million times its number;
- the old message's times, and the status `completed`, or `interrupted` if the
  message was still being written.

The thread is made by `system` on the `server` and has `historyOrigin: "v1_import"`.

## What surprised

- Upstream writes `progress: null` on every subagent item that has none,
  because the wire projection sets the key to `undefined`.
- Byte budgets count the stored form (absent keys left out), not the wire
  form: `talia_contracts::stored::with`.
- Upstream's notification source kind `command` is `background_command` in
  the talia contract types.

## What the redesigned web app reads

- A command's output that is cut for the wire keeps its count of failed tests,
  and a file change without counts from the agent gets them from its diff or
  its texts (`counts.rs`, `tests/upstream/record.mjs`).
