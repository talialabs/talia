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
  leave a running run without an owner. After the write, errors belong to the
  executor and `start` answers `Ok`.
- `load.rs`: ensure, resume, or replace a native session the agent lost.
- `controls.rs`: `RunControls`, with the move to a new native session when the
  loss only shows when the prompt is sent.
- `prompt.rs`, `notes.rs`: the text the agent gets.
- `handoff.rs`, `history.rs`: what the agent missed. Messages of runs that ended
  before the agent took them go along with the next message, as text, with their
  files. When the native session is gone or cannot be trusted, a new one gets a
  summary of the whole thread, and the user sees "Recovered context". This is
  the part of `ContextHandoffService.ts` and `handoffBudget.ts` for one provider
  thread.
- `delivery.rs`: the session wrapper that puts all of this before the user's
  words. A handoff is stored as `pending` before the prompt goes out and as
  `inline` once the agent took it; after a start that failed in between, the
  next turn moves to a new session, because nobody knows what the old one holds.
- `settle.rs`, `failure.rs`: the error item and the ended run; redaction.

`tests/upstream/record.sh` runs upstream's service over the scenarios in
`scenarios.mjs` with fake services and stores calls, events and the handed-over
run in `recorded/`. `tests/it/world.rs` has the same fakes.

## What is refused with a plain error

Each ends the run with an error item that says so, before the session opens
where possible. The first two are the rest of T28.

- History of another provider thread that waits for this run: a fork, a provider
  switch, a side chat.
- A lost native session of a forked thread, whose conversation starts in another
  thread. With attempts left it is loaded again first.
- Links to composer context and quoted answers (`t3-context://`,
  `t3-citation://`). The web app writes these for chips (images too) and
  quotes; upstream's `projectComposerContextForProvider` turns them into text.

## What is missing without an error

- A stopped turn the agent did not keep is not found out (`nativeTurnKept`), so
  its message is not sent again.
- History that quotes a thread or an answer has no hint on how to read it
  (`withContextSources`).
- History always goes into the prompt; `inject_history` (Codex) is not used.
- `T3CODE_CONTEXT_HANDOFF_TOKEN_CAP` is not read; the cap is upstream's default.
- The "Recovered context" item asks for the first place of its run with
  `Write::turn_item_at_run_start`. Until the store follows that field, the item
  shows after the user's message.
- Prepared compactions are not used.
- Removed worktrees are not recreated, and their setup script does not run: the
  session fails to open with `t3_workspace_missing`. There are no checkout
  leases and no launch slots for delegated tasks.
- After a change of model the stored context usage has no window from the new
  model (`getModelContextWindow`).
- Codex only: message references, receipts for steers carried into a restart,
  and the check for rejected history. Antigravity only: `/logout`.
- Turn analytics.

## Surprises

- `recover_lost_session` sends the prompt itself; its caller must not.
- The context prefix turns a native resume into a prompt ("Continue where you
  left off."), also for a session that cannot resume.
- An empty `/compact` counts as started, other refusals do not.
- Upstream writes an empty event list to ask whether a run is still current. The
  recordings leave those out.
