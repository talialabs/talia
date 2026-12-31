# talia-search

Searching threads: across them (`orchestration-v2/ThreadSearch.ts`) and inside
one (`ThreadFind.ts`).

## What exists

- `orchestration.searchThreads`: message hits, and on request the older settled
  matches with their thread-list rows. An agent's search is the
  `talia_kernel::ThreadSearch` port.
- `orchestration.searchThread` and `searchThreadStream`: the counts, the active
  occurrence, the list of entries around it, the first match ahead of the rest,
  the start taken from a search snippet, forked history, answered question
  cards and the replies a rendered page hides.
- The text find searches, one entry per block as the chat shows it
  (`shared/threadFindText.ts`, `proposedPlanText.ts`), and where a query occurs
  in it in UTF-16 units (`threadSearch.ts`).
- A client that sends no skills gets the provider's, and the server config
  says `threadFind`, `threadFindProgressive` and `threadFindServerSkills`,
  without which the web app does not ask.
- A search takes turns for two of the store's four readers and stops when its
  caller gives up. Find renders off the runtime, a long thread with up
  to three helping threads, which all searches of a server share, and keeps the last thread rendered (8192 entries, 2 MiB) until one
  of the threads it shows changes.
- Find keeps how often each entry held each of the last eight queries, as
  upstream does, until a thread it shows changes. The same query again, the
  next hit and going back to words that were typed before read only the
  thread's last sequence, however long the thread is, and answer in one frame.
- What find keeps goes after a minute without a find, as upstream's does.
- Find reads the rows' columns first (`talia_timeline::read::history_projection`),
  as upstream reads an index, and in full only messages, plans, cards and
  compactions, and the tools of a run with an empty reply. The rest, most of a
  long thread's bytes, is neither read nor decoded.
- The older settled threads a letter scored are kept for the next one, as
  upstream keeps them: nothing is read while nothing is written
  (`talia_store::Store::commits`), and after a write the rows are read again
  but only changed threads decoded. Nothing is kept past 20,000 threads or
  8,000,000 UTF-16 units of their scored fields.

The recordings are upstream's own code on made-up input:
`upstream/make-palette.mjs`, `make-search.mjs`, `make-find.mjs`,
`make-thread-find.mjs`.

## What a letter costs

`tests/it/many.rs` (ignored, made-up threads with pull requests and an issue,
optimised code, one machine under load), a letter after the first:

| settled | before | nothing written | after a write |
|--------:|-------:|----------------:|--------------:|
|     200 |  10 ms |            1 ms |          5 ms |
|   2,000 |  80 ms |            6 ms |         30 ms |
|  10,000 | 420 ms |  as before (1) |     as before |

Two typed letters match most threads and cost more (20 ms at 2,000): each
match is asked what the user last wrote, as upstream does.

(1) These 10,000 threads hold 10.1 million units, past upstream's bound, so
neither server keeps them. With the bound lifted most letters took 35 to 55 ms
and two typed letters 105 to 150 ms.

## What differs or is missing

- Markdown is read by `pulldown-cmark`, not upstream's remark plugins. Known to
  differ: single-tilde strikethrough, an image given by reference, a file path
  in a raw `<code>` element. Not looked at: Codex directives, emphasis next to
  CJK text, a plan's mentions of skills.
- A legacy message whose composer context is still in its text is searched as
  written (`upgradeLegacyContextMessage` is not ported).
- A message that a retry sent again (`retryOfRunId`) is not found, as in the redesign's upstream:
  talia's app does not show it, so a hit would lead nowhere. The pinned upstream does not store it.
- An agent's search reads and decodes every thread each time; upstream reuses
  the unchanged ones there too.
- Upstream also keeps folded fields by their text, so past the bounds above it
  does not fold them again.
- A write by another process (only `talia`'s own commands, which add no
  threads) does not end what is kept; upstream's `data_version` would.

## Surprises

- Effect writes a result's members in the order the code built them, not the
  schema's: `navigation` comes before `match`.
- A file link's chip names two parent folders even where one would tell the
  files apart.
