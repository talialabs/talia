# talia-opencode

OpenCode 1.x as a provider: `provider-opencode/src` (`driver.ts`, `adapter.ts`,
`OpenCodeServerOwner.ts`, `OpenCodeServerLedger.ts`, `status.ts`) on top of
`opencode serve`, over HTTP and server-sent events. `OpenCodeFeature` registers
it. The scripted agent is `parity/fake-opencode`; scenarios 50 to 58.

## What exists

- The provider list: installed or not, version and compatibility, signed in or
  not, models and their options, skills, commands, a server somebody else runs,
  and upstream's words for what is wrong.
- A thread: streamed text and reasoning, commands, file changes, reads,
  searches, web search, MCP and other tool calls, the list of steps, retries,
  failures, token usage, Stop, the same session after a restart of talia.
- Permission requests and questions, the runtime modes, plan mode, variant and
  agent of a model, image, text and PDF attachments, slash commands, the user's
  MCP servers, steering.
- Subagents as threads of their own, nested, asked, stopped and ended with the
  session (`session/subagents.rs`).
- Work OpenCode starts by itself (a background task ended) in a run of its own
  (`session/wake.rs`).
- Rollback and fork, through a fork of OpenCode's session (`session/history.rs`).
- Titles, branch names and commit and pull request texts (`text.rs`), in a
  session that may only read and is removed again.
- The models of a folder with a configuration of its own.
- OpenCode Go's usage limits (`go.rs`), against what upstream reads of the same
  made-up home folders (`tests/oracle/limits.mjs`).

## Processes and access

- `process.rs` starts `opencode` (each in a process group of its own) and ends
  that group.
- `ledger.rs` records the servers talia started under its state folder. After a
  crash it ends a group only when the running process still is the one recorded,
  and it deletes only its own entries. A server somebody else started is never
  in it.
- `owner.rs` and `server.rs` share one server among the sessions of an instance.
  `session/open.rs` gives a server talia started the MCP token of the session,
  and gives an external server none.
- `permissions.rs` decides what OpenCode may do without asking, and
  `session/children.rs` writes that into the sessions of subagents: when one
  appears, when a `task` call names it, and before each prompt.
- A question or request that no turn takes is refused, so that OpenCode does not
  wait for ever.
- talia writes none of OpenCode's own files. It reads two, only in `go.rs` and
  only once the user allows usage access: `auth.json` and, read-only, the
  credential table of `opencode.db`, for OpenCode Go's key. The key goes to
  `https://opencode.ai/zen/go/v1/usage` and nowhere else; what is published is
  its SHA-256. Never for a server somebody else runs.

## Missing

- OpenCode 2 (another protocol): refused with a sentence that says so.
- Background compaction (Labs, `backgroundCompactionEnabled`): upstream's
  OpenCode adapter does it, talia's does not yet, so with the switch on a
  thread compacts as before. See below.
- Go usage limits were never tried against opencode.ai itself. A redirect is
  not followed. The usage of a Console workspace is OpenCode 2's.
- The provider list's interval checks everything (`talia-providers`), so it
  sends the key every time, also of an account without Go. Upstream reads the
  limits of a ready OpenCode then only where it has windows or the last read
  failed.

## Background compaction, what is left

Nothing of it is written here. The server's side and the calls a session
answers are commit `eca1f76c3` on `feat/compaction`: `SessionRuntime`'s
`prepares_compaction`, `compaction_threshold`, `prepare_compaction`,
`apply_prepared_compaction` and `discard_prepared_compaction`
(`talia-provider`). Joined with team/agents `d1799e3a0` it conflicts only in
`talia-sessions/src/idle.rs`: keep both, `pending = works || serves ||
compacting`. Upstream is `provider-opencode/src/server/adapter.ts`.

- The switch, read live: `dyn SettingsReader` in `feature.rs`, passed on in
  `Host`. `OpenSession::background_compaction` is set for Codex only.
- A running root turn reports `tokenUsage` after each step
  (`reportRunningUsage`). Without it no copy is ever started: talia reports
  usage only when a turn ends.
- `compaction_threshold`: `openCodeAutoCompactThreshold`, from `GET /config`
  and the model's limits (`CatalogModel` keeps only the window now).
- `prepare_compaction`: fork before the message after the last completed
  reply, check the copy, `summarize` with `auto: false` (20 minutes). A dropped
  or failed call aborts only its own summary and deletes only an unchanged copy.
- `apply_prepared_compaction`: only while the source is idle and unchanged;
  what came after the cut goes into the copy as one synthetic `noReply` message
  with `t3CompactedFrom`; refused when it would not fit. Then the thread moves
  to the copy, and back when the copy is discarded.
- Closing the session stops preparations and deletes unused copies.
- Rewind and fork to a turn before the switch: follow `t3CompactedFrom` to the
  old session (`findBoundarySession`; `session/history.rs`).
- `parity/fake-opencode` has `fork` and a `summarize` that writes no summary;
  a scenario needs one that does, and `noReply`.

## What surprised

- OpenCode's answer to a prompt does not say the prompt was taken: the turn is
  admitted only when the server has also shown the message, and an `idle` that
  comes first must be asked about again (`session/events.rs`).
- Upstream against itself differs in the order of events when a scripted agent
  answers at once, so the fake waits between them.
- A server ended by a signal has exit code 0 in upstream's sentence.
- After OpenCode died, upstream's next turn on that thread fails too.
- A server somebody else runs that stops answering leaves its turn running, in
  upstream too: it watches the exit of its own server only, and its SDK opens a
  broken stream again for ever (read in the code, not run). Only a stream the
  server ends in order fails the turn.
- A turn OpenCode starts by itself has no prompt: its events are held until a
  run takes them, and only then read, in the order they came.
- In a fork, upstream names OpenCode's thread record in rows and requests, and
  the thread the turn was asked of in the turn and its end. The two ids differ.
