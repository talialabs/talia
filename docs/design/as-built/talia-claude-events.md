# talia-claude-events

Claude's messages in, `AdapterEvent`s out: the part of upstream's
`ClaudeAdapter.ts` between the CLI's stdout and the server. No I/O; time,
random ids, the model catalog (`Models`) and file reads (`Lookup`) are given.

## What exists

- `ClaudeEvents`: one per adapter session. The order of calls is in `lib.rs`;
  `tests/it/replay.rs` (`Side`) is a small working process side. Every call
  returns a `Step`: events to send, then `Action`s to do.
- Session init and native thread ids, text and reasoning streaming (50 ms),
  tool calls and results, plans (TodoWrite, the Task tools, ExitPlanMode), goals,
  notices, compaction, usage and cost, API retries and abandoned attempts,
  failures and limits, steers, interrupt, exit and silence of the process,
  subagents with their own threads, the suggested next message, workflows (their
  card, a thread per agent from the progress Claude reports, Stop), scheduled
  wakeups and cron jobs as background work (`wakeups.rs`), and what agents'
  transcript files hold (`transcript.rs`, read through `Lookup`).
- Proof: `scripts/regenerate-claude-events.sh` runs upstream's adapter at the
  pin under Node on 91 scripts (`tests/upstream`): upstream's own recorded
  transcripts and ones written for this. It records every event after every line
  (`tests/fixtures`, one step a line). The replay compares all of them, events, field by field.

What the process side has to do besides the calls in `lib.rs`:

- `startup_phase("launch" | "resume")` before it opens a CLI; the first line
  ends the phase.
- `steer` before a steer is written and `steer_sent` or `steer_failed` right after
  it, all under one lock. `Action::SteerWaits` asks for `calls_before_steer`: the
  calls to move to the background. `may_move` says whether one still has to, and
  `call_moved` that it did.
- `Action::OfferWake` asks for a turn: the main agent speaks and none runs. Its lines
  are kept until `start_turn` gets a continuation. `abandon_background` when the CLI
  with the tasks is gone for good, `start_failed` when a turn could not start.
- `set_attachments_used` after a prompt was accepted. Upstream adds the
  length of the content as JSON, so a plain text counts its quotes too.
- `ProcessFailure::known_message` only for texts upstream's
  `knownProviderFailureMessage` knows; otherwise nothing, and the turn fails
  with "Provider turn failed."

## What is missing

The list in order of what a person notices is in `talia-claude.md`. Of it, this
crate would hold: the capture of MCP
apps and the background compaction threshold.

## Not compared with upstream

- The `Action`s: upstream does those things inline. Tests only use
  `CloseProcess` and `StopTurn`.
- A continuation, `steer_failed`, `release_held`, `tool_requested` for tools other
  than ExitPlanMode, notices about auto mode and bypass, old long subagent thread
  ids. Prompts and steers with app context or attachments are compared in
  `tests/it/turns.rs` of `talia-claude`.
- An MCP result that contains `t3McpApp` is always wrapped; upstream looks closer.

## What surprised us

- Upstream's codec writes keys that are `undefined` as `null`. The comparison
  ignores that on the event itself, but not inside its records.
- Upstream leaves out `pendingBackgroundTasks`, `contextUsage` and `goal` of a
  provider thread and `extensionStatuses` of a session until it has something to
  say. `talia-contracts` does the same now (`Defaulted`), so the allowance for
  the written defaults in `tests/it/replay.rs` (`is_default`) can be taken out.
- `createOnly` on a subagent's thread means that the subagent was known before,
  not that the thread is new.
- After a process ends, the session shows `launch` until the next one opens.
- Upstream reads files while it handles some lines (tasks, results of
  subagents), which delays the lines after them. The recorder waits for that.

## What the redesigned web app reads

- What fills the context window (`tokenUsage.breakdown`): `get_context_usage`
  is asked before a result ends a turn, for two seconds. A compaction sends an
  empty split, and `talia-log` keeps the measured rows while the conversation
  grows (`carryProviderTurnContextUsage`).
