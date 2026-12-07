# Verifier: the answer key from upstream

The Rust server is checked against upstream T3 Code by replaying upstream's own recorded conversations and comparing the final state. This directory holds the answer key and the tools that produce it.

- Upstream commit: `5c94125ba96bf33835f8d2eddedd13bef4dee550` in [pingdotgg/t3code](https://github.com/pingdotgg/t3code/commit/5c94125ba96bf33835f8d2eddedd13bef4dee550). Fetch it with `git fetch --depth 1 https://github.com/pingdotgg/t3code.git 5c94125ba96bf33835f8d2eddedd13bef4dee550`.
- Generated on 2026-12-07 with Node 26.13.1 and pnpm 12.14.0, on macOS arm64.
- Background reading: [docs/upstream/15-test-harnesses-as-verifier.md](../docs/upstream/15-test-harnesses-as-verifier.md).

## What is here

| Path | What it is |
|---|---|
| `expected/<driver>/<fixture>.json` | One file per recording in upstream's registry: 150 files. |
| `expected/<driver>/extra/*.json` | 8 runs from one-off upstream tests that reuse a recording with a changed transcript. |
| `volatile.json` | Fields that differ between upstream runs, per file. Do not compare these. |
| `upstream-dump/` | The hook added to upstream's test harness, and the script that runs it. |
| `tools/stability.py` | Compares several dump runs and lists the fields that vary. |
| `tools/finalise.py` | Turns one raw dump run into `expected/`. |

Recordings per driver: claudeAgent 37, codex 25, opencode 22, kiro 16, acpRegistry 13, fx 11, cursor 10, pi 8, muse 8.

## One expected file

Each file is everything needed to replay one recording and check the outcome.

| Key | Content |
|---|---|
| `fixture`, `driver`, `testName` | Which recording, for which provider. |
| `variant` | Model selection, runtime policy override and other per-provider options. |
| `fixtureInput` | Upstream's high-level description of the test: the user steps. |
| `commands`, `steps` | What the harness does: commands to dispatch, clock advances, waits. Commands are in wire JSON. |
| `transcript` | The provider conversation to replay, after upstream's rewrites. `expect_outbound` entries are what the server must send; `emit_inbound` entries are what the provider answers. |
| `workspace` | Always `<workspace>`. Substitute the replay workspace path, here and inside `transcript`. |
| `projectionThreadIds` | The threads the test looks at. |
| `result.projections` | Final thread projections, by thread id, in wire JSON. **This is the main thing to compare.** |
| `result.shellSnapshot`, `result.capturedShellSnapshots` | Final sidebar state, and snapshots taken mid-run. |
| `result.commandOutput` | Live command output per turn item. |
| `result.storedEvents` | The event log upstream wrote. For reading, not for comparing: see below. |
| `workspaceFilesAfter` | Files in the workspace at the end, with SHA-256 of each. |
| `encoding` | Which encoder produced each part. All parts are `codecJson`, Effect's canonical JSON form. |

Some transcripts contain temp paths and a home directory from the machines upstream recorded on. Those are part of upstream's public recordings.

## How to compare

Three upstream runs of all 158 files were compared.

**Canonicalise both sides first.** Rename these by order of first appearance, as `tools/stability.py` does:

- UUIDs. Upstream's come from a seeded generator, but a different implementation will draw them in a different order.
- 40-character commit hashes. The test repository is created fresh, so hashes depend on the wall clock.
- The workspace path.

**Then the final state must match exactly, except for the fields in `volatile.json`.** After canonicalising, 127 of 158 files were identical across all three runs. The other 31:

| Files | What varies | Why |
|---|---|---|
| 28 codex | `providerTurns[].startedAt` | Comes from the real clock, not the test clock. |
| 2 of those | `providerSessions[].createdAt` | Same. |
| `claudeAgent/claude_background_subagent_after_root` | Ids, token usage and timestamps on one node | A race in upstream. |
| `claudeAgent/claude_background_subagent_lifecycle` | Timestamps on one turn item and one checkpoint | A race in upstream. |
| `kiro/kiro_tool_call_read_only_on_request` | Status of one turn item | A race in upstream. |

**Do not compare event logs.** Between two upstream runs the order of events changed and so did some of their timestamps. Compare `result.projections` and the shell snapshots.

Timestamps other than the volatile ones come from upstream's test clock, which starts at 1970-01-01T00:00:00Z and advances only when a step says so. A replayer needs the same kind of clock for timestamps to match.

## What the recordings exercise

Only 8 command types appear in all 158 files: `thread.create`, `message.dispatch`, `run.interrupt`, `runtime-request.respond`, `checkpoint.rollback`, `queued-run.cancel`, `thread.model-selection.set` and `thread.fork`. Upstream has 59 public command types; the other 51 are not covered by this answer key.

The harness steps a replayer must support: `dispatch`, `advance_clock`, `await`, `await_all`, `await_thread_idle`, `await_no_background_work`, `await_run_steerable`, `await_run_status`, `await_run_turn_item`, `release_replay_gate`, `respond_to_next_runtime_request` and `capture_shell_snapshot`.

Upstream's own assertions passed on every run that produced these files (160 of 160 tests). Those assertions are code and are not carried over; the exact comparison above is stricter than they are.

## Regenerating

Needed when the pinned commit changes.

```sh
# 1. Check out upstream at the pinned commit and install its dependencies.
#    Node must match upstream's package.json (26.13.1 at this pin).
git clone https://github.com/pingdotgg/t3code && cd t3code
git checkout 5c94125ba96bf33835f8d2eddedd13bef4dee550
ELECTRON_SKIP_BINARY_DOWNLOAD=1 corepack pnpm install --frozen-lockfile   # about 4 GB

# 2. Dump three times.
for n in 1 2 3; do path/to/talia/verifier/upstream-dump/run.sh . /tmp/dump$n; done

# 3. Find the fields that vary, then write the answer key from one run.
python3 -I path/to/talia/verifier/tools/stability.py /tmp/dump1 /tmp/dump2 /tmp/dump3 \
  --write-volatile path/to/talia/verifier/volatile.json
python3 -I path/to/talia/verifier/tools/finalise.py /tmp/dump2 path/to/talia/verifier/expected
```

One dump run takes about two and a half minutes.
