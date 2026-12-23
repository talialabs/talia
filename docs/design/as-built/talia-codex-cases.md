# Upstream's `CodexAdapter.test.ts` against talia

One line a case, by the line of its `it` in the file at the pin (`e6cb4d2b65`).
**same**: the named test shows it. **repaired**: it was different, and the named
test failed before. **read**: looks the same in the code, no test shows it.
**different**, **missing**, **n/a** with why.

Tests without a file stand in `crates/talia-codex/tests/it/cases/`, where each
carries the line of its case; "oracle" is `src/oracle_tests.rs`, whose expected
values upstream's own code wrote. A scenario is one of `parity/scenarios/`.

## Turns, Stop, steering, retries

| # | Case | Verdict |
|---|---|---|
| 88 | context usage is the last turn's, not the sum | same (settings.rs 2142, scenario 16) |
| 123 | only the receipt of the replacement prompt takes its steers along | read (`events/steers.rs`) |
| 156 | text is flushed before an item and a turn end | same (replies.rs 4908, scenario 16) |
| 861 | an app-server that never answers `thread/start` | same (threads.rs) |
| 900 | `config/read` or `turn/start` is never answered | same (threads.rs) |
| 940 | the model Codex resumed the thread with | same (threads.rs) |
| 1312 | who asked for a turn (6) | same (settings.rs) |
| 1361 | a wake by a notification is not typed by the user | same (turns.rs) |
| 1377 | resumes without a prompt | same (turns.rs) |
| 1408 | the continuation prompt without a goal | same (turns.rs) |
| 1433 | a steer whose speed Codex refuses | same (turns.rs) |
| 1469 | a steer is pending until Codex records it (…) | same (turns.rs) |
| 1569 | a plan cut off by a Stop | same (turns.rs) |
| 1611 | a turn id of an earlier run (2) | **repaired** (turns.rs): the run went on in the old turn. **Different** on purpose: the old turn is stopped before the new one is sent |
| 1885 | a Stop of a queued turn waits for its start | **repaired** (turns.rs): with a goal that Codex did not pause, the person waited eleven seconds instead of ten |
| 1974 | a Stop while the start is given up | same (turns.rs) |
| 3738 | retries after overload and late interrupts (16) | same (`it/again.rs`) |
| 4013 | a Stop during a retry (2) | same (`it/again.rs`) |
| 4063 | a steer during the wait for a retry | same (`it/again.rs`) |
| 4111 | the start of a retry fails or stalls | same (`it/again.rs`) |
| 4153 | an error Codex gets over | same (failures.rs) |
| 5614 | commands that start around the answer to a Stop | same (commands.rs) |
| 5669 | commands of subagents at a Stop | same (agents.rs) |
| 6748 | a turn stays open until its Stop is confirmed (2) | same (agents.rs) |

## Failures and limits

| # | Case | Verdict |
|---|---|---|
| 764 | the app-server exits while nothing runs | same (threads.rs) |
| 2606 | what a turn leaves unfinished | same (failures.rs) |
| 2703 | a turn a hook stopped | same (failures.rs) |
| 2763 | a warning of a hook | same (failures.rs) |
| 2805 | …without its colours | same (failures.rs) |
| 4221 | a command the reviewer denied | same (failures.rs) |
| 4280 | a retry stalls at a limit | same (failures.rs) |
| 4365 | failures get their kind and the end of a limit | same (failures.rs) |
| 4504 | a limit's end is said as soon as Codex says it (2) | same (failures.rs) |
| 4579 | an error of an unknown kind | same (failures.rs) |
| 5579 | Codex exits with a command in the background | same (commands.rs) |
| 5742 | a command of a failed turn ends before it | same (failures.rs) |

## Approvals and questions

| # | Case | Verdict |
|---|---|---|
| 968 | tools of the app that a hook pushed (…) | T93's (`feat/agent-tools`) |
| 1064 | a lasting yes where it can be kept | same (approvals.rs) |
| 1105 | a tool of the app is remembered for the project | same (settings.rs) |
| 1217 | an app is let in once | same (approvals.rs) |
| 1271 | what full access still asks | same (approvals.rs) |
| 2142 | a question Codex does not wait for | same (settings.rs) |
| 2219 | an answer has the id of the question | same (approvals.rs) |
| 2372 | a yes for the session | **repaired** (approvals.rs): a yes that came after the mode had changed counted once the mode was back |
| 7514 | files of an approval, out of order | same (approvals.rs) |
| 7584 | all files of a change | same (approvals.rs) |
| 7663 | what an approval grants beside the reason | same (approvals.rs) |
| – | `execCommandApproval` and `applyPatchApproval`, which no case has | **repaired** (approvals.rs) |

## Replies

| # | Case | Verdict |
|---|---|---|
| 2032 | a prediction only when it is on and a person wrote | same (`it/goals.rs`, scenario 52) |
| 2092 | …although its usage cannot be written | read (`session/suggest.rs`) |
| 2116 | …and its usage without a text | read (`session/suggest.rs`) |
| 4611 | every part of a thought (2) | same (replies.rs) |
| 4724 | only the last try of a reply (…) | same (replies.rs) |
| 4908 | replies of every phase | same (replies.rs) |
| 4992 | a reply cut off by a Stop | same (replies.rs) |
| 5066 | pictures in a reply (…) | same (replies.rs) |
| 5148 | pictures that are not ready | same (replies.rs) |

## Commands and tools

| # | Case | Verdict |
|---|---|---|
| 5219 | the end of a command wakes the thread | same (commands.rs) |
| 5282 | …but not of one the user stopped (…) | same (commands.rs) |
| 5378 | a command whose end Codex did not tell | same (commands.rs) |
| 5433 | commands end with their thread | same (commands.rs) |
| 5506 | a command is stopped after its turn (…) | **repaired** (commands.rs): a command that Codex did not end counted as stopped, and could not be stopped again |
| 5927 | tools that wait and monitors | same (commands.rs) |

## Loading, archiving, undo, fork

| # | Case | Verdict |
|---|---|---|
| 450 | how many turns an undo takes back | same (`it/history.rs`, scenario 40) |
| 562 | a fork ends with the chosen turn | same (`it/history.rs`, scenario 41) |
| 582 | …and counts turns when it has no id | same (`it/history.rs`) |
| 747 | the shared Windows job | n/a (Windows) |
| 784 | one `initialize` for two threads | same: it is sent when the session opens (`it/unload.rs`) |
| 823 | a version rated broken is refused | same (status.rs, scenario 53): `talia-providers` refuses it |
| 1695 | history goes into the thread (3) | **repaired** (history.rs) |
| 1755 | MCP servers, thread ids and skills of a session | same (threads.rs) |
| 2453 | notes go back after a compaction by an old Codex (2) | **repaired** (threads.rs) |
| 2536 | `/compact` | same (T59, scenario 16) |
| 3149 | default effort, compaction beside turns | same (settings.rs; the catalogue's default: oracle) |
| 3260 | a resume without history, and its phases | same (threads.rs) |
| 3321 | the effort at a resume and a fork | same (threads.rs) |
| 3352 | an archived thread is taken out once (5) | **repaired** (archive.rs) |
| 3446 | a finished thread is archived once | **repaired** (archive.rs) |
| 3480 | …also when an earlier session did it (4) | **repaired** (archive.rs) |
| 3520 | …not when Codex finds it no more | **repaired** (archive.rs) |
| 3548 | …again after a fork took it out | **repaired** (archive.rs) |
| 3607 | a resume while the thread closes | same (`it/unload.rs`) |
| 3649 | a title during a slow resume | same (`it/sign_in.rs`) |
| 3698 | another client writes to the thread | same (threads.rs) |
| 6545 | an undo interrupts a late subagent | same (agents.rs, scenario 47) |
| 6604 | an archived thread at an undo and a fork | same (threads.rs) |
| 6681 | an undo that is repeated (2) | same (threads.rs) |

## Subagents

| # | Case | Verdict |
|---|---|---|
| 6045 | a late subagent wakes the thread | same (agents.rs, scenario 46) |
| 6100 | …but not one that works | same (agents.rs) |
| 6142 | a subagent outlives a retry (2) | same (agents.rs) |
| 6221 | the effort of a subagent (…) | same (agents.rs) |
| 6284 | an empty last word | same (agents.rs) |
| 6377 | a subagent goes on in a new session | same (scenario 45) |
| 6491 | an old state of a subagent (…) | same (agents.rs) |

## Goals

| # | Case | Verdict |
|---|---|---|
| 6817 | a run goes on with its goal | same (`it/goals.rs`, scenario 50) |
| 6862 | `/goal resume` of a blocked goal | same (`it/goals.rs`) |
| 6925 | a Stop pauses the goal first | same (`it/goals.rs`) |
| 6978 | a goal Codex leaves lying | same (`it/goals.rs`) |
| 7014 | a goal waits for a delegated task | same (`it/goals.rs`) |
| 7093 | who wakes a goal (…) | same (`it/goals.rs`) |
| 7156 | a turn nobody asked for is stopped | same (`it/goals.rs`) |
| 7215 | a goal goes on after a restart (…) | same (`it/goals.rs`, scenario 51) |
| 7341 | a goal that cannot be read then (3) | same (`it/goals.rs`) |

## Settings and servers

| # | Case | Verdict |
|---|---|---|
| 186 | plan mode and effort as Codex has them (2) | same (oracle, scenario 16) |
| 222 | the policies of the four modes | same (oracle) |
| 269 | other folders of a project | same (oracle) |
| 300 | what an MCP app shows is untrusted | same (threads.rs 2453) |
| 333 | the log of the protocol | **missing**: talia writes one for no provider |
| 2257 | an MCP server is signed in to only when it is not connected | same (`it/sign_in.rs`, scenario 32) |
| 2308 | servers that do not start (2) | same (settings.rs) |

## Audio

| # | Case | Verdict |
|---|---|---|
| 2859 | which of a WAV and a second file are heard (6) | same (`src/audio_tests.rs`, oracle `audio.json`) |
| 2931, 2964 | the box sizes of an M4A | same (oracle `audio.json`) |
| 2989, 3090 | the decoded budget | same (`src/audio_tests.rs`) |
| 3044 | the data URL limit | same (`src/audio_tests.rs`) |

## Not now (the order of 2026-12-22): MCP apps

5796, 5842: **missing**.

## `CodexProvider.test.ts`

| # | Case | Verdict |
|---|---|---|
| 142 | one helper reads the skills of several folders and ends after 30 seconds | **repaired** (tests/it/status.rs): a Codex was started for each folder |
| 186 | closing the provider stops a check | read (`status.rs`) |
| 214 | the options of a model | same (scenario 44, `it/managed.rs`) |
| 287 | the standard speed without a default | read (`status.rs`) |
| 336 | the preferred model is the default | T102's |
| 351 | whose quota is spent | same (`src/routes.rs`) |
| 384 | the modes that requirements allow | read (`status.rs`) |

## `CodexHomeLayout.test.ts`

| # | Case | Verdict |
|---|---|---|
| 71 | which home is for what | same (`src/home_tests.rs`, oracle `homes.json`) |
| 96, 187, 228, 262, 331 | what of a home is shared, private, dropped, refused | same (`src/home_tests.rs`, oracle `homes.json`) |
| 157 | a maintenance lock of the account | **different** on purpose: it stays and is told, talia removes no file of Codex |
| 308 | the account's home is the shared one | same (`src/home_tests.rs`) |
| 368, 398 | links on Windows | n/a (Windows) |

`CodexInstallation.test.ts` (17 cases) is about the managed Codex, which is T83's.
