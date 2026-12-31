# A large home

60 projects, 3,000 threads, three of them with 2,000 turns and long tool outputs,
invented text only; a 930 MB database. `crates/talia-server/tests/web/large/`:
`seed.mjs` (upstream's server and the scripted agent write a few turns),
`grow.mjs` (makes the rest out of them), `measure.mjs` (a headless browser and
`/proc`). talia gets the home by `talia import`, upstream's server a copy of it.

talia is a release build (`cargo build --release`, without debug info): of
cf24b977 for the first table, of 5e5f38a4 for the second. Earlier numbers in this
file were from a release build of 67618451. Upstream
runs from its TypeScript sources, which makes its start slower than a packed one.
One run each, on a shared machine with a load of 20 to 40 on 16 cores, 31 GB of
memory and swap in use: read a difference of less than twice as none.

## A home that was in use

Upstream has run over the home once, so most of its threads are settled (2,648).

| What one waits for, in ms | talia | upstream |
| --- | ---: | ---: |
| Start until the server answers | 180 | 4,700 |
| Start until the list of threads shows | 4,600 | 8,500 |
| The list, on a server that runs | 3,600 | 3,300 |
| Open a thread of 2,000 turns | 840 | 850 |
| Scroll 40 turns back | 1,900 | 950 |
| Jump to its start | 400 | 320 |
| Jump back to its end | 350 | 370 |
| Send in it, until the answer | 720 | 720 |
| Search all threads | 1,010 | 560 |
| Open a hit far up in it | 2,200 | 1,200 to 2,300 |

| The server's memory, in MB | talia | upstream |
| --- | ---: | ---: |
| At rest | 300 | 670 |
| After all of the above | 380 | 610 |
| At most | 380 | 690 |

## A home nobody settled

The same home before any server ran over it: each server settles as it starts.

| What one waits for, in ms | talia | upstream |
| --- | ---: | ---: |
| Start until the server answers | 180 | 5,300 |
| Start until the list of threads shows | 4,600 | 10,500 |
| The list, on a server that runs | 3,600 | 4,000 |
| Open a thread of 2,000 turns | 800 | 690 |
| Scroll 40 turns back | 1,090 | 880 |
| Jump to its start | 420 | 360 |
| Jump back to its end | 470 | 310 |
| Send in it, until the answer | 640 | 630 |
| Search all threads | 530 | 500 |
| Open a hit far up in it | 1,700 | 2,400 |

Memory: talia 270 MB at rest and 370 at most, upstream 660 and 690. These talia
numbers are from before commands were left out of a history page (below).

## Found and fixed

- A jump to the start took 11.6 s: talia did not know `detach=1` and sent every
  row on the way, 50 requests and 5.3 MB. It now sends upstream's detached page
  (`talia-timeline`, `history.rs`), the same bytes as upstream's here.
- On a home nobody had settled the list took 22 s, opening the long thread
  2.2 s, a message 3.1 s and a search 3.4 s: the web app had 3,000 rows. talia
  did not settle yet (`talia-settlement` was not connected). See the table above.
- Scrolling back waited 1.5 to 2.5 s for the first older page, in most tries.
  The wait was in the server, not the browser: a proxy in front of it saw the
  request arrive at once and the answer begin 1.4 to 1.9 s later, while one
  reader thread waited for the disk and read 26 to 29 MB. The database was in
  the page cache when the server started and part of it was gone by the request
  (as little as 14 % was left), on a machine short of memory. `history_page` read the payload of
  every item of the thread, 14 MB, 9 MB of it commands and what they printed.
  It now chooses among commands by their columns and reads in full only those of
  the page (`talia-timeline`, `records::item_index`), the same bytes as upstream's
  in the comparisons of pages. In eight starts, four of each build in turns: with the database
  cached the first page took 110 to 190 ms in both; without it the build before
  read 26 to 28 MB and took 1.9 to 2.1 s (twice), the new one read 19 MB and took
  1.1 s (once). The wait is shorter, not gone.

- The server held about 300 MB at rest with 30 MB in use. The list of 3,000
  threads is built on whichever thread is free, and glibc gives each thread a
  pool of its own that keeps what was freed in it: with nobody connected talia
  held 68 MB, after the first list 261, after the fifth 309, and 156 once told to
  give freed memory back (`malloc_trim`). `talia-memory` now asks for two pools
  before the first thread starts. d506da86, two runs each, the setting given from
  outside (`MALLOC_ARENA_MAX=2`):

  | In MB | before | with two pools |
  | --- | ---: | ---: |
  | At rest | 304, 297 | 120, 121 |
  | At most | 394, 370 | 162, 169 |

  One pool held 104 at rest and mimalloc 230; fewer tokio threads alone (four)
  287. The setting exists in glibc only; macOS needs none (`macos.md`).
- A page of older history took the server 110 to 170 ms with the database
  cached: all items, runs and attempts of the thread were read and decoded for
  each. It is now chosen from the rows' columns (`talia-timeline.md`). One page
  of the 2,000-turn thread, a release build each way, three runs in turns: 135 to
  148 ms of processor time before and 46 to 53 after, a jump to the start 126 to
  149 and 42 to 48, the same bytes. With the database out of the page cache the
  queries of the index read 10 MB, not 19: the user's and the agent's messages
  are still read for which they are.
- After a restart of the machine, or once the database has left the page cache, the
  list of a home with 3,312 threads took 3.3 s, all of it one reader that waits for
  70 MB in small pieces. With two more that read ahead of it (`talia-shell.md`) the same
  statements took 1.4 s, with one 1.8, with three 1.2; with the database in memory
  0.26 s either way. That is SQLite alone on an invented database. The server
  itself as released, rehearsal 72 and then 73, each on its own copy of that database and
  asked in turns, medians of 6 (list) and 3 (archive) with nothing in memory, and of 10 to 14 in memory:

  | In ms | 72 | 73 |
  | --- | ---: | ---: |
  | The list, not in memory | 3,124 | 1,541 |
  | The list, its newest 256 threads in memory | 2,447 | 1,296 |
  | The list, in memory | 351 | 417 |
  | The archive, not in memory | 8,594 | 1,709 |
  | The archive, in memory | 410 | 429 |

  The loss in memory is why the help now begins with one reader and two parts.
- The archive of a home with 3,312 threads, half of them archived, took 8.6 to 9.1 s with the
  database not in memory. 5.9 s of it counted the messages of each thread, 243 MB read for 72,000
  numbers. An index of 1.4 MB (`talia-store.md`) makes that 0.3 s and 6 MB; the archive then takes
  3.3 s. SQLite alone, on an invented database of 3.6 GB.

## Still behind

- The list is built without copying its rows since 3db7a9b4 (`talia-shell.md`):
  about a fifth less processor time for the list itself. The browser's whole
  scenario is mostly other work, so there it does not show: 10.9 to 11.4 s of the
  server's processor time before, 9.8 to 11.1 after, three runs each in turns at
  a load of 22 to 46. Memory at rest went from 122 to 131 MB to 112 to 114; at
  most it stayed at 177 to 186. `measure.mjs` now reports processor time.
- Deferred work is not built (`talia-thread-stream.md`), so a page of long
  turns is heavier than upstream's.

## Reading the whole history (27 December)

After our pin upstream made about 40 commits "… no longer reads the whole history". Whether talia needs them was
measured, not read: release 0.1.0-rehearsal.39 and upstream's pin on the home above with 900 threads and one of 2,000
turns (7,200 steps, 14 MB). One run of each server, at a load of 3 to 9; in it each command was
sent 3 to 9 times and the median taken, but archive and delete only once. In ms:

| In the long thread | talia | talia, a short thread | upstream's pin | What upstream did later |
| --- | ---: | ---: | ---: | --- |
| Snooze | 18 | 3 | 49 | #63373 |
| Settle | 21 | 4 | 53 | #63669 |
| Fork | 50 | 5 | 138 | #63958 |
| Stop, until the turn has ended | 25 | 14 | 88 | #64231, #64353 |
| A turn, sent until ended | 191 | 111 | 608 | #62802, #65915 |
| The same with 30 changes of the provider (10 MB of handoffs) | 252 | 105 | | #65290, #65504 |
| Find in the thread, first letter / next | 204 / 8 | 5 / 3 | 472 / 22 | #63096 |
| Archive | 108 | | 128 | |
| Delete | 225 | | 162 | #62966 |
| Mark as unread, before the repair below | 144 | 5 | 12 | |

So none of upstream's commits is worth taking for speed: nearly all of talia's reads name the rows they want, and to
read all runs of 2,000 turns takes about 15 ms. Delete is the exception. It reads everything and is slower than
upstream's pin, but a thread is deleted once and it takes a quarter of a second, so #62966 was left too. The same reads are behind a delegated task's question, its end, its
follow-up and its stop (#63372, #64306, #64412, #64990, #64019) and a schedule that steers (#65008); those were read,
not measured. #65692 (a scan at the start) is not in talia.

Two reads of talia's own were too wide and are repaired: "Mark as unread" read every step for a usage limit or a failed
compaction, and an agent that settles its own thread had all its runs, messages and steps read every second until its
turn ended.

In the browser on the same home, talia and upstream: open the long thread 447 and 646, scroll 40 turns back 634 and
679, jump to the start 228 and 181, back to the end 161 and 390, a message until its answer 562 and 471; memory at rest
150 and 591 MB. Search over all threads, asked without the browser: 7 and 14. The lag of the first table in scrolling
and searching is gone.
