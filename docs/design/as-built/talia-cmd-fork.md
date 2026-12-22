# talia-cmd-fork

Conversations that go on elsewhere: in another thread (a fork, a side chat), back in the thread they
came from, or on another provider instance. `CmdFork` is the feature.

- It handles `thread.fork`, `thread.merge_back` and `provider-session.detach`.
- It provides the kernel port `ContextHandoffs` (`talia-kernel/src/handoffs.rs`): what an agent must
  be told of a conversation it did not have. `talia-cmd-message` and `talia-cmd-queue` ask it while
  they decide on a run, `talia-cmd-thread` for `thread.model-selection.set`, `talia-turn-start` when
  an agent has lost its session or cannot copy one.

| File | |
|---|---|
| `fork.rs` | `thread.fork`: the new thread and a transfer that waits for its first message |
| `capture.rs` | a fork or merge back of the latest turn waits for the checkpoint of that turn, outside the locks |
| `start.rs` | the first run of a fork (native copy or told), a side chat's, and the run after a merge back |
| `merge.rs` | `thread.merge_back`: a transfer that waits for the next message of the parent |
| `detach.rs` | `provider-session.detach` |
| `switch.rs` | what becomes of the agent's session under another selection (`ProviderSwitchService.plan`) |
| `history.rs` | the handoff of a switch, of a restart on another provider, of an imported thread; the history a fork inherited |

The rules both sides share (which runs are covered, budgets, the text) are in
`talia_rules::{history, handoff}`. `talia-turn-start` renders the text into the prompt.

## How a fork becomes a conversation

1. `thread.fork` stores the thread and a pending transfer. There is no run and no agent.
2. The first message resolves the transfer. On an instance that can continue the source's native
   conversation it stays `native_fork` and pending; otherwise the run gets a `context_handoff`.
3. `talia-turn-start` copies the native conversation up to the forked turn (`talia-claude` copies
   the transcript). If that fails, the run is told the history instead.
4. Later turns are like those of any other thread. The fork's own list of runs starts at 1; what it
   inherited is read through its `forkedFrom`, also across a fork of a fork.

A fork works in the source's folder: it copies `worktreePath` and `branch`. A worktree of its own is
a matter of the launch (`talia-launch`), not of this command.

## Missing

- `provider-session.detach` is compared as a decision only; no test sends it through the server.
- `t3_thread_transfer`, the agents' tool for forks and merge back, is `talia-mcp`'s.
- `thread-content.purge` and `attachment.cleanup` have no handler. Whoever builds them must keep what a
  live fork of the deleted thread still shows (`Reads::is_run_shown_by_live_fork`).
- Native forks exist for Claude only; other agents have no adapter yet. The copy was never tried
  with the installed `claude`.

## Proof

`tests/upstream/cases.mjs` compares the three commands with upstream's orchestrator, and
`talia-cmd-message/tests/upstream/{forked,switched}.mjs` and the `account*`, `forked*`, `imported*`
cases of `talia-cmd-queue` the runs that follow. `talia-turn-start`'s `fork-*`, `side-*` and
`switched*` recordings compare the prompt and the calls to the agent, `talia-claude`'s `fork …`
scenarios the copy. `talia-server`'s `first_turn::forks` and `first_turn::accounts` do it through
the socket with a scripted Claude: also after a restart, after the loss of a session, with turns
taken back, in a worktree and with the source deleted. The browser walk has "a fork" (with a merge
back) and "a side chat"; both pass on upstream too.

## Surprises

- `ProviderSwitchPlanError` has an empty message. The user sees the innermost cause.
- The order in which ids are drawn differs: a message draws session, transfer, switch handoff,
  imported handoff; the queue draws transfer, handoff, imported, session.
- A handoff is planned with the run, but the history is taken again at the start of the turn when a
  rewind happened in between.
- `thread.merge_back` checks the modes of the fork, not of the thread it is sent to: the fork's lock
  is not held.
- The id of a new thread group is `crypto.randomUUID`, so those three recordings differ in every
  run of `regenerate.sh`.
