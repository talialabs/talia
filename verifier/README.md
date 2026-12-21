# Verifier: upstream's behaviour, recorded

talia is checked against upstream by replaying upstream's own recorded conversations and comparing the result. Upstream's result depends on scheduling: two runs of the same conversation end differently. So each recording here has two parts, made in the same run:

- `expected/<driver>/<name>.json`: the conversation, and the final state upstream reached.
- `tapes/<driver>/<name>.json`: everything that crossed the border between core and provider side, and the order in which everything that can race happened. A core that follows the tape has no choice left, and must reach that final state exactly.

Upstream commit: `e6cb4d2b65827c6501f672e31905e6acb7667c6a` (`scripts/upstream-pin.sh`). Made on 2026-12-21, Linux x64, Node 26.14.0.

## Status: not finished

| | |
|---|---|
| Recorded | 159 conversations: claudeAgent 39, codex 28, opencode 24, kiro 16, acpRegistry 13, cursor 11, fx 11, pi 9, muse 8. Upstream's own assertions passed in the recording run (165 of 165 tests; 6 tests do not go through the fixture runner and have no tape). |
| Verified | One playback inside upstream, on an idle machine: all 159 ended with the same final state and the same event log. |
| Not verified | The goal is 5 playbacks of 5, also with the CPU busy. That has not been done, so nothing here is proven stable yet. The files were played in their raw form, before `finalise.py` put `<workspace>` in them, and `run.sh` replaces the script those runs used and has not been run. |
| Left | The repeated and busy playbacks. A second set with random order (below). |

## How the recording is made: rest, then one step

Everything in upstream that can race is stopped at a *gate*. When the core is **at rest** (no fiber can run, no I/O and no child process is in flight; waiting for a timer of the test clock, a queue or a gate counts as rest), exactly one gate is opened. What follows from it runs until the core rests again. The order in which gates were opened is the tape.

Recording chooses the gate by a policy. These files use `core-first`: the core's own commits first, then whatever has waited longest, then commits that had to wait for git, then the harness's looks at the state. In playback the tape chooses.

Because the core always runs to rest between two steps, reads need no decision of their own: a read happens as early as it can, in the state the last step left.

## The tape

`entries` is the log. Each entry has `k`, its kind, and `t`, the test clock in milliseconds. `ready` on an entry names what else was waiting; it is information only. An entry's index is its position in `entries`. Three classes:

**Decisions.** Do them, one at a time, each with the core at rest.

| `k` | What to do | Where in the pipeline |
|---|---|---|
| `commit` | Let one waiting write transaction of the event store run. `write` says which: the sink's `method`, `commandId`/`commandType`, `onlyIf` (`[attempt id, expected run status or ordinal]` of a conditional write) and `events` as `[type, id, status]`. `stored` is what it appended, `[sequence, type, id, status]`; absent means nothing, because the condition did not hold. | `EventSink.commitThenPublishNow`, before the transaction begins. Conditions are checked inside the transaction, so after the gate. Publishing follows without a gate. |
| `commit.batch` | Let the provider commit worker take one batch and commit it. `take` lists the snapshots in it: `event` (index of the entry that brought it), `key`, and `dropped` for one that a later snapshot of the same key replaced. `stored` as above. | `ProviderCommitBatch`, just before the worker takes from its queues. All provider streams share one worker. The commit inside a batch has no gate of its own. |
| `command.begin` | Dispatch the `n`th command of this `type`. | Harness, before `orchestrator.dispatch`. |
| `clock` | Move the test clock to `to`. A move of the scenario is cut at every time something sleeps until, so one move wakes the sleepers of one moment. | Harness. |
| `look` | Let the harness's waiting loops (`await_run_status` and the like) read the state once. Looks that changed nothing are not on the tape. | Harness. |
| `gate.release` | The scenario releases a gate of the scripted provider. | Harness. |
| `end` | The scenario is over; read the final state now. | Harness. |

**Provider side.** Playback stands in for the adapter and does these, also one at a time and at rest.

| `k` | What |
|---|---|
| `event` | An event of a session's stream. Consecutive entries with the same `batch` are handed over together. |
| `call.end` | The answer to the call `id`: `ok`, `error` or `defect`. With `interrupted: true` it is the core's doing instead. |
| `stream.end` | The stream ends or fails; `interrupted: true` as above. |
| `continuation.offer` | A continuation request, with the names of its `callbacks`. |
| `callback.begin` | The provider side runs the effect the core passed to `dispatchIfCurrent`. |
| `scope.closed` | The adapter has finished closing the session. |
| `gate.reached`, `gate.finish_armed` | What the scripted provider tells the harness. |

**Consequences.** The core does these by itself. When it rests, all of them up to the next decision or provider entry must have happened, and none after it: `call.begin` (with arguments), `stream.start`, `scope.closing`, `callback.end`, `command.end`, `delivered` (the core told the adapter that the turn item of entry `event` is stored).

**Notes.** `query`, `read` and `mcp` are answers to questions that take no part in the order. `query` holds the first answer of an adapter member for given arguments and each later change of it.

Values are upstream's wire JSON. A key that held `undefined` is `null`. An effect passed as an argument is `<effect>`; `openSession`'s `promptSuggestions` and `backgroundCompaction` are such flags and are not compared.

### Following a tape

1. Bring the core to rest.
2. Check that the consequences before the next decision or provider entry have happened. If one is missing or there is one too many, stop: the core diverged at this entry.
3. After a `commit` or `commit.batch`, compare `stored` and `take`.
4. Do the next entry and go back to 1.

Compare ids up to renaming, but one to one: the first time two ids meet they are bound. The recorder gives the core, the provider side and the fixture different random generators, so ids are equal only where they are the same thing. (The first attempt's notes describe accidental equal ids; these files have none by construction.)

`TaliaSched.ts` (gates and rest) and `Player` in `TaliaTape.ts` are the reference.

## The final state

`result.projections`, `result.shellSnapshot`, `result.capturedShellSnapshots` and `result.commandOutput` must match after renaming UUIDs, 40-character commit hashes and the workspace path. So must `result.storedEvents`, which a free-running core could never match. There is no list of volatile fields any more: values from upstream's real clock, such as `startedAt` of Codex turns, come in through the tape.

`commands` and `steps` are what the harness does, `transcript` is the provider conversation, `fixtureInput` and `variant` say which test it was.

## Where upstream's result depends on scheduling

Two free runs differed in 35 of 159 conversations: all 28 of Codex (`startedAt` of provider turns, from the real clock; 8 of them in more) and 7 others: `acpRegistry/tool_call_read_only_on_request`, `claudeAgent/tool_call_denied_write`, `cursor/queued_turn`, `fx/fx_early_stop`, `kiro/kiro_supervised_write`, `opencode/opencode2_inbox`, `pi/thread_rollback_after_stop`. The causes seen, and the entry that settles each:

- When the harness sees a pending request, before or after the item that shows it is stored: `look`.
- Which snapshots share a commit batch, and which are replaced before they are stored: `commit.batch`.
- The order of commits of the run, the request handler, commands and the checkpoint worker: `commit`.
- Clock steps relative to a run's start or a session's opening: `clock`.
- What the provider says while git captures a checkpoint: the order of `event` and `commit`.
- Two consumers of one event (the old and the new attempt after a restart) writing the same record: `onlyIf` on `commit`.

No conversation is known that cannot be pinned, but see the status above.

These files hold few merges: 129 of 1,919 batches have more than one snapshot, and 51 snapshots are dropped. `TALIA_TAPE_POLICY=random:<seed>` opens gates in random order and should cover more. A first try was stopped halfway; in it `acpRegistry/acp_elicitation` failed upstream's assertion, because the harness looked between the request and its question. Tapes whose run fails upstream's assertions must be left out.

## Regenerating

```sh
. scripts/upstream-env.sh
wt=~/code/t3code-wt/tapes
git -C "$TALIA_UPSTREAM" worktree add --detach "$wt"
(cd "$wt" && ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 "$OLDPWD/scripts/heavy" pnpm install --frozen-lockfile --offline)

verifier/upstream-tape/run.sh record "$wt" /tmp/tapes /tmp/recorded       # about 5 minutes
verifier/upstream-tape/run.sh play "$wt" /tmp/tapes /tmp/played           # about 5 minutes
python3 -I verifier/tools/playback.py /tmp/recorded /tmp/played
python3 -I verifier/tools/finalise.py /tmp/tapes /tmp/recorded verifier

git -C "$TALIA_UPSTREAM" worktree remove --force "$wt"
```

`tools/stability.py` compares free runs (`run.sh plain`).

`harness.patch` puts the gates into upstream: three files of the core (`EventSink.ts`, `ProviderCommitBatch.ts`, `ThreadViewers.ts`) and three of the test harness.

## Private data

Everything comes from upstream's public fixtures. Home directories and temp paths in the transcripts are those of upstream's own recordings. The files were searched for the name, account and host of the machine that made them, for email addresses (only `t3code-test@example.com`) and for tokens.
