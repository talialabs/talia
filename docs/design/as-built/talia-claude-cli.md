# talia-claude-cli

Starts and talks to the `claude` CLI, doing what the Agent SDK 0.3.321 does for
upstream's `ClaudeAdapter.ts`. It knows nothing of threads, events or storage.

## What exists

- `Query` and `Messages`: the message stream and one method per control
  request, with timeouts and cancellation. `Options` covers what upstream sets.
- `command`: argv and environment as the SDK builds them. `executable`: finding
  `claude` and its version.
- `ProcessSpawner`: upstream's process-group launcher and watchdog, the stderr
  tail, stop by stdin end, SIGTERM and SIGKILL, and the marker cleanup.
- `Message`: the raw JSON plus typed views; unknown kinds and fields are kept.
- `handlers`: permissions, hooks, elicitation, dialogs, in-process MCP.
- `Spawner` and `fake`: a scripted CLI in memory (`ScriptedSpawner`) and as the
  `talia-claude-fake-cli` binary.
- Proof: `tests/oracle/regenerate.sh` records what the real SDK writes
  (`tests/fixtures/sdk-wire.json`); the tests compare with it, replay every
  capture in `verifier/claude-cli/`, and run real processes.
- `Transcripts`: `session_messages`, `subagent_messages` and `fork_session` as
  the SDK's `getSessionMessages`, `getSubagentMessages` and `forkSession`
  (note 26), and `state`, upstream's own `claudeTranscriptState`. It takes the
  environment the session runs in, so there is no history worker. For upstream's
  `headMessageId` after a fork, take the last of the copy's `session_messages`.
- For going back to an earlier turn, `Transcripts` also has `copied_cursor` and
  `undo_memory_writes` (`rewind.rs`), upstream's own too. `tests/it/turns.rs` of
  `talia-claude` compares them.
- `tests/oracle/transcripts.mjs` records the SDK on synthetic files
  (`tests/fixtures/transcripts.json`); on the 2.1.353 transcripts of the live
  run the two also agreed.

## What is missing

- Transcripts: the SDK's session-store paths (upstream passes no store) and
  Windows path forms. NFC of paths on macOS is written but not compared.
- `state` is checked against a reading of `ClaudeAdapter.ts`, not its run: the
  function is local to the adapter's layer.
- `resolveSettings` and finding the message to resume at belong to the adapter.
- `ids` has its own source of request ids and uuids, not `talia-prims`'.

## Checked against CLI 2.1.353

`examples/live.rs` runs upstream's plain path against the real CLI (haiku):
initialize, the control requests, a text turn, a permission allowed and denied,
two interrupts during a tool, resumes, a subagent, a missing session and the
probe. It all worked unchanged, and no line, `system` subtype or content block
was untyped. It costs money, so it is not a test.

- The typed views leave many fields to `raw`. New since the 2.1.337 captures:
  `usageScopes` in `rate_limit_info`, `tool_calls` in `result`,
  `report_message_uuids` in `task_notification`, `accepts_messages` and
  `wakes_on_message` in `task_started`, `context_window` and `model` in the
  `Stop` hook's input.
- An interrupted turn ends with a `tool_result` error, the user text
  `[Request interrupted by user for tool use]` and a `result`
  `error_during_execution` (`terminal_reason` `aborted_tools`), all after the
  `interrupt` response. The process then exits with code 1. A caller that
  closes right after the response, as upstream does, sees neither the `result`
  nor an error.
- Resuming a session that does not exist: the CLI never answers `initialize`,
  writes a `result` whose `errors` say `No conversation found with session ID:`
  and exits 1.
- The crate passes the environment on as given. The adapter must do what
  upstream's `mergeClaudeProcessEnvironment` (`ClaudeHome.ts`) does: set
  `CLAUDE_CODE_ENTRYPOINT=t3-code` and remove `CLAUDECODE`,
  `CLAUDE_CODE_SESSION_ID` and the other variables of a Claude Code session
  that started the server.

## What surprised us

- `resumeThread` does not ask the SDK whether a transcript exists; it has its
  own check (`state`). `getSessionMessages` is for the resume turn itself.
- A transcript over 5 MiB is read from its last compaction, by 1 MiB pieces:
  what a mark on a piece's edge does is copied from the SDK.
- The SDK holds stdin open after the prompt while a permission or hook callback
  may still be needed, so `end_input` waits for the run to end.
- Upstream does not start the CLI directly: a `/bin/sh` script watches the
  process group, so that it dies with the server.
- A request that times out sends the CLI no cancel.
- With no system prompt set, `initialize` still sends `systemPrompt: [""]`.
- A Rust binary survives SIGSEGV and SIGBUS sent to it, so the fake crashes
  with other signals.
- A lone surrogate from the CLI is kept as `talia-json` keeps it. A consumer
  that writes it to a file or a database must call `to_well_formed`.
