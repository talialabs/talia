# talia-acp

The Agent Client Protocol: agents that run as a process and speak JSON-RPC over
its standard streams (T49). Upstream: `packages/provider-acp/src/server/adapter.ts`
and what it stands on. What is special about one agent is a `Flavor`:
`talia-antigravity`, and `talia-acp-registry` for agents a person added.

## What exists

- `wire.rs`: the connection. `runtime.rs`: one process with one session at a time:
  handshake, sign-in, `session/new`, `load`, `resume`, `fork`, `close`, prompts,
  `cancel`, options and modes, and models that a session lists beside its options
  (`session/set_model`). HTTP MCP servers go only to an agent that says it takes them,
  unless the flavor says it does. An agent that does not stop in time is killed.
- `v2.rs`: version 2 of the protocol, turned into version 1 and back, so that the
  rest knows one shape. A prompt of version 2 is only acknowledged, and its turn
  ends when the agent says it is idle (`runtime.rs`).
  A whole message (`agent_message`, `agent_thought`, `user_message`) replaces what
  its id said; the prompt the agent says back is not shown.
- `update.rs`, `model.rs`, `item.rs`, `activity.rs`, `diff.rs`, `grep.rs`: what the
  agent's updates mean, and the timeline items they become.
- `permission.rs`, `policy.rs`, `form.rs`: what the user is asked, what the thread's
  permissions answer by themselves, and questions as forms.
- `prompt.rs`: the instructions, which go into the prompt because the protocol has no
  other place for them, only when they changed since the agent last read them.
- `session/`: the adapter. One lock around the state (`mod.rs`), opening and
  configuring (`open.rs`), turns, steering, Stop, fork (`turns.rs`), one turn's
  record (`turn.rs`), text streams (`text.rs`), requests (`requests.rs`), the
  agent's repeated history (`history.rs`). A mode or model the agent changed by
  the end of a turn is taken over by the thread's selection (`selection.rs`).
- Subagents (`session/subagents.rs`): a call that the flavor reads as one is a thread
  and a task of its own instead of a tool row. They are idle when the turn ends, and
  interrupted after Stop. Where the flavor's subagents outlive turns, they are left
  running however the turn ends, and `session/carried.rs` keeps them until the agent
  says they are over, or Stop or the loss of its process ends them (also an unanswered
  prompt failure). After a turn that neither completed nor failed as the agent says,
  what they say between turns is dropped and an end waits for the next turn
  (`projectsLateUpdates`).
- After the prompt (`session/background.rs`), for a flavor that says it
  `works_after_prompt`: the turn stays open while a command or a subagent works or a
  reply is not over, then ends 3 s after the last word (2 min while a reply is open); a
  command that is silent for 30 min is no longer waited for. What the agent says or asks
  with no turn is held and asks for one (`Continuations`). The flavor's records say which
  subagents still work, sleep or were killed, also for those of earlier turns.
- An agent that only speaks after a turn (`wakes_after_turn`: Copilot, for a background
  agent that finishes) is not held after its prompt; what it says then asks for a turn.
  Where its notifications say whether it works (`session_notice`, `session/noticed.rs`),
  "idle" ends a turn whose prompt is still open (Copilot holds it while an async shell
  runs), and a turn it asked for lasts until then. A compaction it tells of so has the
  instructions said again. Upstream shows nothing of it in the thread, nor does talia.
- An agent of version 2 that a flavor says `follows_work_state` (those from the registry)
  says itself how its work goes (`session/work.rs`). Its turn ends on its "idle", once it
  has said the message back; the answer to the prompt ends nothing. Work it begins by
  itself gets a turn that lasts until it is idle, a permission it asks for between turns
  is settled by the mode or waits for such a turn, and Stop closes its session, as a
  cancel leaves what it runs alive (a session that does not close is killed, where
  upstream reports an error and leaves it). Its terminals (`session/terminals.rs`) are
  shown as the calls that name them, and those it runs behind its turns are listed on
  the thread. Parity: `85-acp-v2-work`, with `parity/fake-acp2`.
- Such an agent's subagents that are sessions of their own (`subagent_update` and
  `session_message`, `session/children.rs`): a card with a thread. Its turn is kept for
  the card (and nothing else of it), over or not, however the turn ended. A turn that
  completed hands it on only when a later one gives the child more; one that was cut
  short (a message that takes its place, a failure) holds what the child says for the
  next turn. Only Stop, the agent's exit or the child's own word ends it. Claude over ACP is
  asked for version 2 (`CLAUDE_AGENT_ACP_EXPERIMENTAL_V2`) and its `Agent`/`Task` calls
  are subagents (`talia-acp-registry/src/claude.rs`, compared with upstream's
  `claudeAcp.ts`; parity `86-acp-claude`). Not as upstream, the first seen in code and the
  rest in made-up turns:
  - A running subagent that is told of by calls, named again by a later turn, is not
    written again; upstream writes it with its words so far as its result. (When its own
    turn is cut short its card gets them, as upstream's does: `restate_subagent_calls`.)
  - A call of a session below a child keeps the child's ids (upstream prefixes
    `session:<id>:`), so two with one id are shown as one.
  - Some replies of the parent lack upstream's `final_answer` phase.
  - What a child says after its turn is written at once; upstream holds it 400 ms.
- A command that a reply leaves running is listed on its thread
  (`pendingBackgroundTasks`, `session/roster.rs`) until the turn its end asks for has
  started, or that turn never runs, or it has said nothing for 30 min. It keeps the
  session from being released when idle, and Stop ends it, unless it was given up for
  silence.
- What a call of the server's own tools shows is taken from the MCP endpoint where the
  agent reports nothing or a summary of it (`session/recovery.rs`, `McpSessions`), and an
  `html_render` call gets its page back the same way, found by what the call was given.
  The matching is compared with upstream's `McpProviderSessions` (`talia-provider`).
- Not as upstream: a turn of an earlier run that is still open when the thread's next run
  starts is stopped first (`end_orphan`), where upstream refuses the new one with
  `previous_turn_active`. A turn the agent goes on with by itself is still refused so.
  The wait for idle subagents at a turn's start runs in a task of its own, so that a Stop
  which gives up the start cannot leave the prompt's answer unfollowed (no test).
- A to-do list with a `planId` is the session's; version 1's `plan`, which has
  none, is the turn's own (`Turn::own_plan`).
- `/compact` goes to an agent that compacts by its own command only if it offers
  one, and a completed one is shown as "Context compacted".
- An agent's own requests (`native.rs`, used by `session/native.rs`; only Kiro
  has them): a message queued into the running turn (`steering`), compaction
  (`compactSession`, which stands where a prompt would), a fork at an earlier
  turn (`forkFromTurn`), and the wait before a cancel or a steer sent right
  after a prompt (`cancelAfterPromptStarts`).
- A Stop waits for no steer: `steer_natively` holds no lock and after each wait
  checks the turn it was sent into, not whether some prompt runs, since the next
  turn can have begun. A message that is a prompt of its own (`Shared::steer`)
  holds `transitions` while it is composed and sent, as upstream's permit: disk
  reads, but no wait for the agent's answer.
- `Flavor`: how the agent is started, which mode a policy means, how a model is
  chosen, what a message sent into a turn does, and a `Rewrite` that puts the
  agent's updates into the general form before they are read.

- `servers.rs`: the MCP servers a session is given. A stdio command is named by its
  absolute path, and `Flavor::loaded_mcp_servers` names what the agent's own
  configuration has already, which is not given again. An agent that takes no MCP
  over HTTP is given `talia acp-mcp-bridge` (`talia-acp-bridge`) in place of each
  server it could not reach, and in its environment what `acp-mcp-call` needs; a
  call it makes from its shell is shown as a call of that tool.

Another ACP agent is a `Flavor`, a `ProviderStatus` and a `DriverFactory`.

A failure that nobody wrote words for is typed for `talia-provider`: `auth_required` (-32000, not for
Kiro) says to sign in, and an exit says the code or signal. The agent's own text and stderr are not
shown.

## What differs from upstream

- After Stop, and for another session than the open one, a permission or a question is
  cancelled. Upstream cancels for another session only with agents that wake on such
  requests; here every agent's are cancelled, as long as `agy` is the only one.
- A turn the agent asked for is refused when Stop or a lost process came between, but the
  check and the creation of its run are two steps (upstream holds a lock over both): in
  between, an empty run appears.
- Stop ends the row of a command that an earlier turn gave up. Upstream drops what it
  knew of it when a turn runs, and the row says "running" for good.
- A turn that Copilot asked for while it had not yet said whether it works ends with
  what it had said. Upstream has no end for it.
- A line longer than 16 MiB ends the agent. Upstream has that limit for `agy`, here all
  agents have it.

## What is missing

- Of work after the prompt, what only other agents than `agy` have: monitors and
  background tasks named by the agent.
- **Subagents**: what one says and calls in its own session is read in its thread,
  also after the turn it began in (`child_update`; the child sessions of version 2 have
  `children.rs`). Of an agent of version 1, what arrives before the call that names it is
  dropped, and such a subagent alone is not background work: the thread shows as idle
  while it goes on, as upstream. Missing:
  - A child session of version 2 that starts a subagent by a call of its own: the call
    is shown, no subagent is made of it (`child_frame`).
- A child of version 2 that worked when its turn ended, is over before the next turn or
  in it and is launched anew there: it gets a new card. Upstream carries that one into
  the next turn too, so by its code the launch changes nothing (read, not tried).
- No watch for an agent that has gone silent (upstream has one for Antigravity).
- Prompt suggestions are not asked for (of an agent of
  version 2 upstream asks when the setting is on). A question that
  opens a web page is declined.
- MCP over the protocol itself (`mcpCapabilities.acp`): such an agent gets the
  bridge.
- Audio in the general prompt.

## Commands an agent has its client run

An agent whose flavor says so (`client_terminals`; today only Devin) is told
`"terminal": true` and sends `terminal/create`, `output`, `wait_for_exit`, `kill` and
`release`. `terminals.rs` keeps them, `terminals/process.rs` runs them and
`session/client_terminals.rs` decides. (`session/terminals.rs` is something else: the
terminals an agent of version 2 runs itself and only reports on. The two never meet: the
client's are offered only in version 1, where a call's terminal is put in as text before
anything else reads the call.)

- **The approval is `session/request_permission`**, as upstream has it: `terminal/create`
  shows no card. It runs only what the thread's mode allows by itself or what a person
  allowed: "once" holds for the rest of the turn, "always" for the session, both for every
  command and not only for the one that was shown (upstream's rule, kept). It holds also
  for the agent's other session ids, and a later change of the mode does not take an
  "always" back. Everything else
  is refused with upstream's sentence. Plan mode changes nothing here (as upstream): a
  thread with full access runs commands while it plans, a supervised one asks.
- **A command** gets the session's folder or the one the agent names, the environment of
  the agent's instance and of the workspace, and the variables of its own thread (its id,
  and the address and token of the thread's MCP server, for `acp-mcp-call`). Those of
  another thread are taken out, and a native session that is not known to be a thread's, as
  a subagent's, gets none. A line without arguments goes to `/bin/sh` (`shell_commands`).
- **Limits** are upstream's: 16 running, 64 not released, 4 MiB of output of one by
  default and 8 at most, 16 MiB of all of a session together; the oldest is cut, at a
  character. The last 32 released ones are kept, for the call that shows them.
- **The end of one** is TERM to its process group and to every process that carries its
  mark, then KILL after 5 s for what is still in the group or carries the mark. On a Mac
  `talia-mac` tells both, asked every 100 ms; if `ps` does not answer, all 5 s are given. It comes with `kill`, `release` of a command that still runs,
  Stop, the end of the session, of the agent and of talia (the watchdog pipe, if talia is
  killed).
- **`release` of a command that has ended by itself** ends its process group alone, as
  upstream does (TERM, KILL after 5 s for what is still in it). What left the group on
  purpose (`setsid`: a server the agent started, `tmux`, `gpg-agent`) goes on, and Stop or
  the end of the session after it does not look for it: the terminal is gone. Upstream
  leaves it too (`tests/oracle/terminals-detached.mjs`). Before the release, Stop and the
  end of the session still end it by its mark.
- Upstream does not end a terminal at a soft Stop but leaves that to the agent, and at a
  Stop after the end of the turn it does nothing if only terminals are left
  (`adapter.ts:14374`). talia is stricter: both end them, and nothing begins again before
  the next turn.
- **Not covered**: a command that both clears its environment and leaves its group. If
  talia is killed with SIGKILL, only the group ends; a child that left it (`setsid`) stays.
  Where `watch.rs` gives an agent up by itself (`runtime.kill()`),
  its terminals are not ended; only Antigravity gets there today, which has none. Terminals
  are not in the memory scope of the agent.
- Between turns the last turn's mode holds, so in a mode that asks only a session's
  "always" lets a command run.

## What surprised us

- A message sent into a running turn is a second `session/prompt`. The agent answers
  both, often at the same moment. Each is awaited in its own task, so the second could
  be dealt with first, and end the turn before the first was counted. `waits_for` asks
  the connection whether the earlier answer has already come.
- After a Stop upstream starts the agent anew, begins a session of its own in it and
  only then reopens the thread's. talia does the same.
- The step `launch` of a session that waits for a new process is written by another
  writer than the run's events, so nothing orders the two: it can be stored before a
  turn's last text. It is marked, as upstream does, once the cancel has returned,
  which does not change that.
- `agent.cancel()` has a time of its own (15 s, then the process is killed). A shorter
  limit around it drops the kill.
- A task that reads an agent holds its connection, so dropping a start or a session
  kills nothing by itself: `Runtime` kills on drop.
- The agent's records are read off the async threads, while the next message must wait
  (a reply's end is told after what it says of the subagents). So a listener can hand the
  reading loop something to do before it reads on (`wire::Later`).
- A prompt is counted and written under one lock with the check that its turn still
  runs, or a message can be taken as sent after the turn ended.
- A start can be given up at any point (Stop while the agent starts or reopens). The
  session counts as open only once the agent has said so, and as set up only once
  that has worked. `close` can come during a handshake, and looks under the lock that
  a launch and a prompt look under.
- What an agent started can outlive it and hold its output, so two seconds after it
  has exited the pipe is given up.
- Parity scenario 20 can fail on one `mirrorItemId`. The stopped turn's answer and
  its item are two commits, and the thread stream sends one delta only when it reads
  them together. Upstream races the same way: against itself it failed this step in
  one run of three. talia's stream has read them apart every time, so it passes only
  when upstream does too.

## Checked by

`tests/it`: the texts of the prompts, and the session against a scripted agent in memory
(`testing`, a feature that other agents' tests can use too). `talia-antigravity`'s tests
(updates, items, policies, subagents, held turns) and `parity/run` 19 to 25.
