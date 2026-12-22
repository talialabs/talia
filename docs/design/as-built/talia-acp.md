# talia-acp

The Agent Client Protocol: agents that run as a process and speak JSON-RPC over
its standard streams (T49). Upstream: `packages/provider-acp/src/server/adapter.ts`
and what it stands on. What is special about one agent is a `Flavor`; the first is
`talia-antigravity`.

## What exists

- `wire.rs`: the connection. `runtime.rs`: one process with one session at a time:
  handshake, sign-in, `session/new`, `load`, `resume`, `fork`, `close`, prompts,
  `cancel`, options and modes. An agent that does not stop in time is killed.
- `update.rs`, `model.rs`, `item.rs`, `activity.rs`, `diff.rs`, `grep.rs`: what the
  agent's updates mean, and the timeline items they become.
- `permission.rs`, `policy.rs`, `form.rs`: what the user is asked, what the thread's
  permissions answer by themselves, and questions as forms.
- `prompt.rs`: the instructions, which go into the prompt because the protocol has no
  other place for them, only when they changed since the agent last read them.
- `session/`: the adapter. One lock around the state (`mod.rs`), opening and
  configuring (`open.rs`), turns, steering, Stop, fork (`turns.rs`), one turn's
  record (`turn.rs`), text streams (`text.rs`), requests (`requests.rs`), the
  agent's repeated history (`history.rs`).
- `Flavor`: how the agent is started, which mode a policy means, how a model is
  chosen, what a message sent into a turn does, and a `Rewrite` that puts the
  agent's updates into the general form before they are read.

- `servers.rs`: the MCP servers a session is given. A stdio command is named by its
  absolute path, and `Flavor::loaded_mcp_servers` names what the agent's own
  configuration has already, which is not given again.

Another ACP agent is a `Flavor`, a `ProviderStatus` and a `DriverFactory`.

## What is missing

- The protocol's second generation. Upstream offers it, talia offers 1.
- **Work after the end of a turn**: no turn that the agent begins by itself, no held
  back end while something runs in the background.
- **Subagents**: their calls are left out of the thread, they are not shown as
  threads or tasks.
- No watch for an agent that has gone silent, no notice of a retry, of a model other
  than the chosen one, or of an MCP server the agent cannot reach.
- `terminal/*` is not offered. Prompt suggestions are not asked for. A question that
  opens a web page is declined.
- `acp-mcp-call` (tools for agents without MCP over HTTP) and the text about it.
- Audio in the general prompt; a change of mode or option by the agent is not shown;
  `/compact` has no item of its own.

## What surprised us

- A message sent into a running turn is a second `session/prompt`. The agent answers
  both, often at the same moment. Each is awaited in its own task, so the second could
  be dealt with first, and end the turn before the first was counted. `waits_for` asks
  the connection whether the earlier answer has already come.
- After a Stop upstream starts the agent anew, begins a session of its own in it and
  only then reopens the thread's. talia does the same.
- The step `launch` of a session that waits for a new process is written by another
  writer than the end of the turn. In `parity/run 20-antigravity-stop` it comes a
  moment earlier than upstream's in most runs. The live stream then sends the last
  piece of text as two changes instead of one (107 of 108 steps equal, sometimes 108).

## Checked by

`tests/it` (the texts of the prompts), `talia-antigravity`'s tests (updates, items,
policies) and `parity/run` 19 to 22. The session has no tests of its own beside those.
