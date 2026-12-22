# A large home

60 projects, 3,000 threads, three of them with 2,000 turns and long tool outputs,
invented text only; a 925 MB database. `crates/talia-server/tests/web/large/`:
`seed.mjs` (upstream's server and the scripted agent write a few turns),
`grow.mjs` (makes the rest out of them), `measure.mjs` (a headless browser and
`/proc`). talia gets the home by `talia import`, upstream's server a copy of it.

Upstream has run over the home once, so most of its threads are settled
(2,648), as in a home that was in use. One run each, on a shared and loaded
machine: read a difference of less than twice as none. Upstream runs from its
TypeScript sources, which makes its start slower than a packed one.

| What one waits for, in ms | talia | upstream |
| --- | ---: | ---: |
| Start until the server answers | 165 | 5,900 |
| Start until the list of threads shows | 4,600 | 10,700 |
| The list, on a server that runs | 3,700 | 3,800 |
| Open a thread of 2,000 turns | 850 | 830 |
| Scroll 40 turns back | 2,250 | 1,000 to 1,150 |
| Jump to its start | 300 | 290 |
| Jump back to its end | 480 | 340 |
| Send in it, until the answer | 720 | 630 |
| Search all threads | 1,050 | 530 to 1,060 |
| Open a hit far up in it | 2,300 | 2,270 |

| The server's memory, in MB | talia | upstream |
| --- | ---: | ---: |
| At rest | 300 | 510 to 670 |
| After all of the above | 390 | 620 to 640 |
| At most | 390 | 690 |

## Found and fixed

- A jump to the start took 11.6 s: talia did not know `detach=1` and sent every
  row on the way, 50 requests and 5.3 MB. It now sends upstream's detached page
  (`talia-timeline`, `history.rs`), the same bytes as upstream's here.
- On a home nobody had settled the list took 22 s, opening the long thread
  2.2 s, a message 3.1 s and a search 3.4 s: the web app had 3,000 rows. talia
  did not settle yet (`talia-settlement` was not connected). It is now; this was
  not measured again.

## Still behind

- A page of older history takes the server about 110 ms, upstream 50:
  `history_page` reads every item of the thread for one page
  (`crates/talia-timeline/src/history.rs`, `read::history_projection`), upstream
  an index of the rows first.
- Scrolling back: in three of four tries the browser waited 1.5 to 2.5 s for
  the first older page, which the server gives in 110 ms when asked alone. The
  cause is not found.
- Deferred work is not built (`talia-thread-stream.md`), so a page of long
  turns is heavier than upstream's.
