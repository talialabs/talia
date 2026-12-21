# talia-rules

Pure helpers that several orchestration handlers share (task T05): no I/O, no
clock, no random. Records come in as `talia_model::ThreadRecords` or slices;
each function says which lists it needs.

## What exists

| Module | Upstream |
| --- | --- |
| `runs`, `sessions`, `queue`, `context`, `commands`, `delegated`, `providers`, `pull_request_wakes` | `Orchestrator.ts` 717-782 and 867-1940, `QueuedRunOrder.ts`, `contextBoundary.ts` |
| `policy` | `CommandPolicy.ts` |
| `model_switch`, `mailbox`, `compaction`, `interrupt`, `errors` | the files of the same names |
| `titles`, `messages`, `model_selection`, `usage`, `background`, `tool_names` | what those import from `shared` and `contracts` |

## Proof

`tests/upstream/cases/<group>.mjs` calls upstream's own functions, private ones
included (`modules.mjs` names them), and `tests/regenerate.sh` records the
answers in `tests/data/`. `tests/it/<group>.rs` gives the same inputs to Rust.
To add one: a case there, an arm of the same name in the test, regenerate. A
change to one group renumbers the threads of later groups, so their files change
too.

## Missing

- Pull request link upkeep (`withPullRequestWatch`, `syncedPullRequestWatch`,
  `withUntil`, `foldDuplicatesInto`, `legacyPullRequestLink`,
  `threadPullRequestLinksEqual`): linking is not being built.
- Two links name the same pull request when host, repository and number match
  without regard to case. Upstream also reads each forge's URL forms
  (`source-control-core/shared/threadPullRequests.ts`), also for the one link of
  a thread stored before there was a list.
- `askedForLinkedMachine` (linked environments), guest share, voice.
- `nativeSubagentRef`, a field mapping its caller can write.

## What surprised

- `Date.parse` is used on provider timestamps. The crate reads them as a server
  in UTC does; a text without a zone would differ on a server in another zone.
- `userFacingDispatchErrorMessage` walks a JavaScript cause chain. Here the
  caller walks its own chain and `dispatch_error_message` picks from the texts.
- `talia-cmd-message` has its own `wake_work_started_at`, which covers only the
  immediate follow-up of a delegated task; `rules::wake_work_started_at` covers
  all of upstream's cases.
