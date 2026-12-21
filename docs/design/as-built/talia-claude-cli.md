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

## What is missing

- Transcript files: `getSessionMessages`, `getSubagentMessages` and
  `forkSession` are not ported. Resume, resume at a message, fork and continue
  work only as command line options. Note 26 describes the SDK correctly; start
  from it. The first attempt's `transcripts-oracle.mjs` can be reused for the
  SDK side.
- No check against a real `claude`. The captures are from CLI 2.1.337; the
  CLI installed here is 2.1.353.
- `resolveSettings` and finding the message to resume at belong to the adapter.
- `ids` has its own source of request ids and uuids, not `talia-prims`'.

## What surprised us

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
