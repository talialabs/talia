# talia-opencode

OpenCode 1.x as a provider: `provider-opencode/src` (`driver.ts`, `adapter.ts`,
`OpenCodeServerOwner.ts`, `OpenCodeServerLedger.ts`, `status.ts`) on top of
`opencode serve`, over HTTP and server-sent events. `OpenCodeFeature` registers
it. The scripted agent is `parity/fake-opencode`; scenarios 50 and 51.

## What exists

- The provider list: installed or not, version and compatibility, signed in or
  not, models and their options, skills, commands, a server somebody else runs,
  and upstream's words for what is wrong.
- A thread: streamed text and reasoning, commands, file changes, reads,
  searches, web search, MCP and other tool calls, the list of steps, retries,
  failures, token usage, Stop, the same session after a restart of talia.
- Permission requests and questions, the runtime modes, plan mode, variant and
  agent of a model, image, text and PDF attachments, steering.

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
- `permissions.rs` decides what OpenCode may do without asking.
- talia reads and writes none of OpenCode's own files.

## Missing

- OpenCode 2 (another protocol): refused with a sentence that says so.
- Subagents: calls of the `task` tool are not shown, and a permission a subagent
  asks for reaches the thread only through its parent session.
- Turns OpenCode starts itself when a background task ends.
- Rollback and fork: answered as unsupported.
- Background compaction (talia's session interface has no place for it).
- Titles and other text written by OpenCode.
- OpenCode Go usage limits, models of one folder.
- Unit and integration tests of the session: it is proven by the parity
  scenario and the walk only.

## What surprised

- OpenCode's answer to a prompt does not say the prompt was taken: the turn is
  admitted only when the server has also shown the message, and an `idle` that
  comes first must be asked about again (`session/events.rs`).
- Upstream against itself differs in the order of events when a scripted agent
  answers at once, so the fake waits between them.
