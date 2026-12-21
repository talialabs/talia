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
- `prompt.rs`, `notes.rs`, `delivery.rs`: the text the agent gets, and the
  session wrapper that puts the server's notes before the user's words.
- `settle.rs`, `failure.rs`: the error item and the ended run; redaction.

`tests/upstream/record.sh` runs upstream's service over the scenarios in
`scenarios.mjs` with fake services and stores calls, events and the handed-over
run in `recorded/`. `tests/it/world.rs` has the same fakes.

## What is refused with a plain error

Each ends the run with an error item that says so, before the session opens
where possible. Upstream does these with handoffs (T28).

- History that waits for this run: a fork, a provider switch, a side chat.
- **An earlier message that never reached the agent.** After a turn that failed
  to start (the agent was not signed in, for example), every further message in
  that thread is refused, except slash commands. Upstream sends the missed
  messages along.
- A native session that is lost while earlier turns are kept. With attempts left
  it is loaded again first. A thread whose earlier runs were all taken back
  moves to a new session as upstream does.
- Links to composer context and quoted answers (`t3-context://`,
  `t3-citation://`). The web app writes these for chips (images too) and
  quotes; upstream's `projectComposerContextForProvider` turns them into text.

## What is missing without an error

- A stopped turn the agent did not keep is not found out (`nativeTurnKept`), so
  its message is not sent again.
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
