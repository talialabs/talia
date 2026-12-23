# talia-turn-start

Turns a stored run in status `starting` into a running turn. Upstream:
`ProviderTurnStartService.ts` (`start`, `failStartingRun`) and the effects
`provider-turn.start` and `provider-turn.restart` of `EffectWorker.ts`.

## What exists

- `TurnStartFeature` provides `dyn TurnStarter` and handles the two effects.
- `starter.rs`: the order of a start (`checks.rs` refuses, `context.rs` writes the
  notes). Refuse what cannot run, end turns the
  agent may still be working on, take the baseline, open the session, load the
  native thread, write the run as running, call `RunExecutor::start_root_run`.
  The last two happen in a task of their own, so that a cancelled effect cannot
  leave a running run without an owner. The task passes the cancellation on, and
  the executor gives up the start if the run was stopped. After the write, errors
  belong to the executor and `start` answers `Ok`.
- `dropped.rs`: asks a session that can drop a cancelled turn's request whether
  it kept it, marks the ones it did not and starts again, so their messages go
  along. No adapter here answers yet: upstream's only one is Cursor's.
- `load.rs`: ensure, resume, or replace a native session the agent lost, or one
  of Codex whose history it refuses (`rejected_history`): it still loads, but
  every turn in it fails.
- `context.rs`: a message that names threads goes as a reference to an agent that
  reads them itself (`prefers_message_references`). A restart takes along the
  steers the agent did not say it read (`restart_steer_receipts`).
- `controls.rs`: `RunControls`, with the move to a new native session when the
  loss only shows when the prompt is sent.
- `prompt.rs`, `notes.rs`: the text the agent gets. Chips and quoted answers in
  a message are written out by
  `talia_rules::project_composer_context_for_provider`; only the expanded quotes
  count against the length limit, as upstream counts.
- `handoff.rs`, `history.rs`: what the agent missed. Messages of runs that ended
  before the agent took them go along with the next message, as text, with their
  files. A message there that quotes an answer or names a thread says how to
  read them (`withContextSources`). When the native session is gone or cannot be
  trusted, a new one gets a summary of the whole thread, and the user sees
  "Recovered context". This is the part of `ContextHandoffService.ts` and
  `handoffBudget.ts` for one provider thread.
  A handoff that a switch of the provider instance or an import left for the run
  is rendered from `talia_rules::handoff`.
- `fork.rs`: the first turn of a forked thread. Where the agent can, its native
  conversation is copied (`fork_thread` of the session); where that fails, the
  thread is told the history the source has, and the transfer says why. A side
  chat is also told of the turn its parent is in the middle of, or everything.
  A fork that loses its session later is told what it inherited too.
- `rewound.rs`: takes that history again when a rewind happened since it was
  planned.
- `delivery.rs`: the session wrapper that puts all of this before the user's
  words. An agent with `inject_history` (Codex) takes missed messages into its
  own history instead, also before a `/compact`; one that says it cannot gets
  them in the prompt. A handoff is stored as `pending` before it goes out, as
  `injected` once the agent's history has it and as `inline` once the agent took
  the prompt; after a start that failed in between, the next turn moves to a new
  session, because nobody knows what the old one holds. The wrapper passes every other method of
  `SessionRuntime` on (a test reads the trait's list).
- `settle.rs`, `failure.rs`: the error item and the ended run. What may be said and the redaction are
  `talia-provider`'s (`failure.rs`, upstream's `curatedCauseMessages`); the kernel's `SessionError` has
  the adapter's error as its source, so that the walk finds it.

`tests/upstream/record.sh` runs upstream's service over the scenarios in
`scenarios.mjs` with fake services and stores calls, events and the handed-over
run in `recorded/`. `tests/it/world.rs` has the same fakes.

## Worktrees that are gone

`worktree.rs` asks the kernel's `WorktreeRestore` (`talia-vcs`) to check the
thread's branch out again before anything else is read, runs the project's setup
script there, and then starts from the beginning. `/compact` does not bring a
worktree back. `talia-server/tests/it/launches.rs` compares this with upstream.

## The folder while a turn starts

From before the records are read until the run is stored as running, the start
holds the folder (`FolderLeases::start_turn`, `talia-vcs`), so that no undo,
switch, pull or commit works in it. The setup script of a restored worktree runs
without the lease, since it opens a terminal, which waits for starts; then the
start begins again (`Halt::NeedsSetUp`). It also begins again when the thread
has moved while it waited (`Halt::Moved`). `tests/it/folders.rs` has these. The
attempt is noted before the wait, so that a folder that cannot be read ends the
run with a message on the last try and not in an endless "starting".

A copy compacted beside the session (`compacted.rs`) is taken by the next run. The write that moves the
thread onto it, and the choice to keep or delete the copy after it, run in a task of their own: a server
that stops in between must not delete the copy the thread is on (`tests/it/compacted.rs`).

`/compact` while the whole summary of a switch still waits for the agent ends with "Nothing to compact yet".

A message `/logout` never reaches the agent of an instance whose sign-in takes it
(Antigravity): `checks.rs` asks the kernel's `SignInGate::prompt_command`
(`talia-sign-ins`), and the run ends with the card "Provider signed out". Only a
person's message does this, not an agent's or a schedule's.

## What is missing without an error

- After a change of model the window of the new model is known for Claude only (`getModelContextWindow`);
  OpenCode, pi and ACP agents report it with their first usage.
- Turn analytics.

## Surprises

- `recover_lost_session` sends the prompt itself; its caller must not.
- The context prefix turns a native resume into a prompt ("Continue where you
  left off."), also for a session that cannot resume.
- An empty `/compact` counts as started, other refusals do not.
- Upstream writes an empty event list to ask whether a run is still current. The
  recordings leave those out.
