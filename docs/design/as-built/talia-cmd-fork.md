# talia-cmd-fork

What an agent must be told of a conversation it did not have: `ProviderSwitchService.ts`, and the
parts of `ContextHandoffService.ts` that a change of provider instance needs. `CmdFork` is the
feature. It provides the kernel port `ContextHandoffs` (`talia-kernel/src/handoffs.rs`), which
`talia-cmd-message` and `talia-cmd-queue` ask while they decide. It handles no command yet.

| File | |
|---|---|
| `switch.rs` | what becomes of the agent's session under another selection (`ProviderSwitchService.plan`) |
| `history.rs` | the handoff of a switch, of a restart on another provider, of an imported thread; the history a fork inherited |

The rules both sides share (which runs are covered, budgets, the text) are in
`talia_rules::{history, handoff}`. `talia-turn-start` renders the text into the prompt.

## Works

- A thread goes on with another provider instance. If both instances read the same Claude folder
  (`continuationKey`, `claude:home:<real path>`), the new process resumes the same native
  conversation and no handoff is written. Otherwise the agent gets a new native conversation and a
  `context_handoff` with what it missed.
- Going back to an instance resumes its own native conversation, and tells it only the runs since it
  last answered.
- The same for a queued message, for a turn that is stopped and restarted on another provider, and
  for the first message of an imported thread.

## Missing

- `thread.fork` (`Orchestrator.ts:7216-7400`), `ThreadForkService.plan`, and the fork branches of a
  start (`10464-11440`, native `forkThread` with the fall back to a handoff). A turn whose transfer
  is a pending native fork is refused before its session opens.
- `thread.merge_back` (`7400-7570`), `provider-session.detach` (`7058-7108`),
  `thread.project.adopt-folder` (`7110-7160`), side chats.
- `fork_delta`, `side_chat` and `covered_ordinals` in `talia-rules/src/handoff.rs` are written for
  these and have not been compared with upstream. Nothing calls them on a path that runs today.
- `talia-cmd-thread/src/model.rs` has its own copy of the switch decision for
  `thread.model-selection.set`; it does not ask the port.

## Proof

`talia-cmd-message/tests/upstream/switched.mjs` and the `account*`, `imported*` and
`*other-provider` cases of `talia-cmd-queue` compare events, ids and effects with upstream's;
`talia-turn-start`'s `switched*` and `imported` recordings compare the prompt. `talia-server`'s
`first_turn::accounts` moves a thread between two scripted Claude instances and back.

## Surprises

- `ProviderSwitchPlanError` has an empty message. The user sees the innermost cause.
- The order in which ids are drawn differs: a message draws session, transfer, switch handoff,
  imported handoff; the queue draws transfer, handoff, imported, session.
- A handoff is planned with the run, but the history is taken again at the start of the turn when a
  rewind happened in between.
