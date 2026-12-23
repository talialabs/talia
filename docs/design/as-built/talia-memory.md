# talia-memory

glibc's allocator settings, set before the first thread starts: two pools, and
blocks from 256 KB on are the system's own (`large-home.md`). Because `main`
sets them with `mallopt`, `MALLOC_ARENA_MAX`, `MALLOC_MMAP_THRESHOLD_` and
`MALLOC_TRIM_THRESHOLD_` from outside change nothing.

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

What else reads a whole thread: an agent's `t3_thread_read` and find in a
thread (`talia_timeline::read::projection`). Measured as whole subscriptions,
which read the same: the largest thread once leaves 237 MB resident (from 126),
the ten one after another 365, and they stay there. `talia import` is a process
of its own. A large diff and a search over all threads were not measured.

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
- Another allocator that returns pages on its own: a change for the whole
  server. mimalloc held 230 MB at rest where glibc with two pools held 104
  (`large-home.md`).

## How it was measured

A home made with `crates/talia-server/tests/web/large/` (`seed.mjs`, then
`grow.mjs --threads 11 --long 10 --turns 1200`), its answers padded to the sizes
above. A preloaded library in the test server read `mallinfo2` and called
`malloc_trim` when told. Both helpers were thrown away. One or two runs each on
a shared machine.
