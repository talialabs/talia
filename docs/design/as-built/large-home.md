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
  287. The setting exists in glibc only: what talia holds on macOS is not measured.
- A page of older history took the server 110 to 170 ms with the database
  cached: all items, runs and attempts of the thread were read and decoded for
  each. It is now chosen from the rows' columns (`talia-timeline.md`). One page
  of the 2,000-turn thread, a release build each way, three runs in turns: 135 to
  148 ms of processor time before and 46 to 53 after, a jump to the start 126 to
  149 and 42 to 48, the same bytes. With the database out of the page cache the
  queries of the index read 10 MB, not 19: the user's and the agent's messages
  are still read for which they are.

## Still behind

- The list is built without copying its rows since 3db7a9b4 (`talia-shell.md`):
  about a fifth less processor time for the list itself. The browser's whole
  scenario is mostly other work, so there it does not show: 10.9 to 11.4 s of the
  server's processor time before, 9.8 to 11.1 after, three runs each in turns at
  a load of 22 to 46. Memory at rest went from 122 to 131 MB to 112 to 114; at
  most it stayed at 177 to 186. `measure.mjs` now reports processor time.
- Deferred work is not built (`talia-thread-stream.md`), so a page of long
  turns is heavier than upstream's.
