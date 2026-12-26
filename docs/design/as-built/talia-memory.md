# talia-memory

glibc's allocator settings, set before the first thread starts: two pools, and
blocks from 256 KB on are the system's own (`large-home.md`). Because `main`
sets them with `mallopt`, `MALLOC_ARENA_MAX`, `MALLOC_MMAP_THRESHOLD_` and
`MALLOC_TRIM_THRESHOLD_` from outside change nothing.

## The saved usage scan (Dec 26)

A server in real use held 1.6 GB from the first look at usage on. The saved scan
(`usage-scan-cache-v21.json`, 118 MB there) was parsed into one `Value` tree,
twelve times its size, and the records that stay were made between its blocks,
so glibc could give nothing back. Now each transcript's entry stays text until
it is taken. Invented records (119 MB, 1,085,700 of them), other small requests
going on, debug builds of the commit before and after, MB:

| | before | after |
| --- | ---: | ---: |
| At rest | 44 | 44 |
| After the first look at usage, and after five | 1,705 | 302 |
| of that in use | 294 | 275 |
| of that freed, held | 1,385 | 1 |
| Resident at most | 2,032 | 629 |

Loading alone, optimized: 1.5 to 1.9 s before, 1.0 to 1.1 s after. What stays is the
records, about 250 bytes each.

An agent's `t3_thread_read` built the whole thread too, and now reads only its
page in full: six reads of three threads of 34 MB took the server from 68 to 225
MB, now from 67 to 126.

Lesson: a large `Value` tree of which small pieces are kept is what glibc holds.
Borrow the text (`RawValue`) and parse piece by piece.

## Memory after many large threads (row 54, measured Dec 23, no code)

Ten threads of 20 to 37 MB (as sent; invented text) were asked for whole, ten at
once: talia keeps about 800 MB, and does so a minute later. Almost none of it is
in use. It is what glibc holds of freed blocks between blocks that are in use.

**The web app does not meet this.** It asks for a bounded snapshot
(`acceptBoundedSnapshot`), as the native app and a linked environment do. The
same ten threads then answer 0.1 to 0.2 MB each, and the server goes from 128 to
138 MB over three rounds, with or without folded turns. The load test's script
asks for whole threads.

Release build of 8ca74d051, `/proc` and glibc's own counts (`mallinfo2`), MB:

| Whole threads | resident | in use | freed, held | after `malloc_trim` |
| --- | ---: | ---: | ---: | ---: |
| At rest | 129 | 20 | 10 | |
| Ten at once, one round | 802 (957 at most) | 24 | 675 | 148 |
| Three rounds, clients stay | 807 | 26 | 679 | 150 |
| Three rounds, clients go | 625 | 24 | 499 | 145 |

SQLite held 7 to 13 MB. So no cache, subscriber or socket buffer keeps anything.

What else reads a whole thread: find in a thread and the context of a commit
message (`talia_timeline::read::projection`); until Dec 26 an agent's
`t3_thread_read` too. Measured as whole subscriptions,
which read the same: the largest thread once leaves 237 MB resident (from 126),
the ten one after another 365, and they stay there. `talia import` is a process
of its own. A large diff and a search over all threads were not measured.

## A long run that grows (Dec 23)

The endurance run went from 190 to over 1,100 MB in under four hours. On a copy of its
state glibc counted 36 to 45 MB in use all the time; the rest was freed and held,
as above. Two things in the test made it large:

- Its driver asked for whole threads, which the web app does not.
- Its home had been used before. The repositories still had the checkpoints'
  refs (`refs/t3`) of a run with the same thread ids. talia keeps a turn's
  `-start` ref that exists, so each turn was compared with an old state and its
  checkpoint listed about 1,200 files: 97 of the 107 MB of one thread. Delete
  `refs/t3` in the home's repositories before a new run.

Freed and held after whole reads, one at a time and four at once, threads of up
to 1,060 turns, MB:

| | held |
| --- | ---: |
| The run's threads | 640 to 1,310 |
| The same with one file for each checkpoint | 104 to 351 |
| Bounded snapshots | nothing more than before |

With both put right (clean refs, bounded snapshots, four threads at work, a
browser open; 2,110 messages in 100 minutes, one run) resident and swapped went
from 145 to 166 MB, and flattened: 4 MB for each 1,000 messages in the second
half. Memory in use went from 60 to 64 MB, 2.3 for each 1,000 messages (0.9 either
way). The threads grew to 7 MB meanwhile. What the small growth is, is not known;
a slow leak of that size is not ruled out.

## Why nothing gives it back yet

A `malloc_trim` after large answers was written and tried (never merged: commit
ae0821d88 of the local branch `fix/memory-after-large-threads`;
8 MB sent, then quiet for 5 s, then a trim if 64 MB more were held unused than
after the last one). It brings the server back near rest, but it holds
a pool's lock while it works:

| Freed, held | one trim | a small request meanwhile |
| --- | ---: | ---: |
| 508 MB | 86 ms | up to 89 ms |
| 547 MB | 75 ms | up to 74 ms |
| 745 MB | 100 ms | up to 104 ms |
| 763 MB | 73 ms | up to 77 ms |
| 761 MB | 91 ms | up to 94 ms |

Usual small request: 1.5 ms, 19 at the 99th percentile. Load 18 to 26 on 16
cores; under a load of 40 to 100 a trim took 100 to 340 ms. The time is the
kernel's: here `madvise` alone takes 62 to 93 ms for 700 MB (load 27 to 40). The
bar was about 50 ms with no request waiting noticeably, for a case no client of
talia's causes.

## If it comes back

- Trim while less is held, so that each one is short: not tried.
- Read a whole thread into fewer, larger blocks, or stream it row by row: the
  cause, and a larger change in `talia-timeline`.
- Another allocator that returns pages on its own: tried, and not taken, because
  normal use then needs more. mimalloc 3 for the Linux binary (local branch
  `try/mimalloc-linux`; release builds, load 40 to 50, resident and swapped, MB):

  | | glibc, two pools | mimalloc 3 |
  | --- | ---: | ---: |
  | At rest | 148 | 193 to 204 |
  | Normal load, 142 messages | 145 | 277 |
  | Ten rounds of whole reads, a minute later | 1,246 | 246 |

  A whole read of the largest thread took 3.8 to 5.5 s of processor time with
  glibc and 4.6 to 9.8 with mimalloc. The memory of a single one went back within
  about 35 s. Preloaded instead of built in, after the same reads: mimalloc 2
  1,840 MB, jemalloc 5.3 1,430. Mostly one run each.

## How it was measured

A home made with `crates/talia-server/tests/web/large/` (`seed.mjs`, then
`grow.mjs --threads 11 --long 10 --turns 1200`), its answers padded to the sizes
above. A preloaded library in the test server read `mallinfo2` and called
`malloc_trim` when told. Both helpers were thrown away. One or two runs each on
a shared machine.
