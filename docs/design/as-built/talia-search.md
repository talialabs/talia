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
  caller gives up. Find renders off the runtime and keeps the last thread
  rendered (8192 entries, 2 MiB) until one of the threads it shows changes.

The recordings are upstream's own code on made-up input:
`upstream/make-palette.mjs`, `make-search.mjs`, `make-find.mjs`,
`make-thread-find.mjs`.

## What differs or is missing

- Markdown is read by `pulldown-cmark`, not upstream's remark plugins. Known to
  differ: single-tilde strikethrough, an image given by reference, a file path
  in a raw `<code>` element. Not looked at: Codex directives, emphasis next to
  CJK text, a plan's mentions of skills.
- A legacy message whose composer context is still in its text is searched as
  written (`upgradeLegacyContextMessage` is not ported).
- Find reads the whole thread's projection; upstream reads an index of it first.
  It also sends the first match again for a query it has just counted.
- Upstream drops the kept rendering after a minute without a search.

## Surprises

- Effect writes a result's members in the order the code built them, not the
  schema's: `navigation` comes before `match`.
- A file link's chip names two parent folders even where one would tell the
  files apart.
