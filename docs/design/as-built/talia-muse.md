# talia-muse

Muse Code as a provider: `provider-muse/src` (`driver.ts`, `adapter.ts`,
`status.ts`, `modelCatalog.ts`) on top of `muse serve`, which speaks JSON-RPC
2.0 over its standard input and output. `MuseFeature` registers it. The scripted
agent is `parity/fake-muse`; scenarios 66 to 68.

## What exists

- The provider list: installed or not, version, models and the reasoning effort
  of each, and upstream's words for what is wrong. The protocol has no word for
  whether the user is signed in, so `auth` is `unknown`, as upstream says.
- A thread: streamed text and reasoning, commands, file changes, web search and
  other tool calls, the list of tasks, retries, failures and used-up quotas,
  token usage, compaction, Stop, the same session after a restart.
- Approvals and questions, a message into a running turn, image and file
  attachments.
- Subagents and workflows as upstream shows them, and turns Muse starts by
  itself when an agent reports.
- Titles, branch names, commit and pull request texts (`textGeneration.ts`), by
  a `muse serve` of their own that may only read, in an empty folder.
- The account's limits and the name of its plan in the provider list
  (`usageLimits.ts`). Only a running Muse tells them, so there are none until a
  turn has run since the server started.
- The newest release of its channel and, for Muse's launcher, the one-click
  update (`talia-maintenance`).
- What upstream has not, talia has not: no variables of a connected device for
  the session (`withAgentDeviceEnvironment`: nothing at the pin sets them), no
  rollback, no fork, no plan mode, no
  review guide.
- Not as upstream: a turn of an earlier run that is still open when the thread's
  next run starts is stopped first (`end_orphan`), and ended here also when Muse
  says it has no such turn. A compaction is not interrupted, which would take its
  host: it is ended here and Muse takes the new turn after it. Upstream refuses
  the new turn with `previous_turn_active`; a turn Muse goes on with by itself is
  still refused so.
- Not as upstream, on purpose: Muse takes 500 typed characters for an answer.
  Upstream refuses a longer one. Here it goes into a text file among the
  thread's attachments, and the answer names its path. No record names the
  file: `thread_attachment_ids` works its id out again, so that it goes with the
  thread.

## How it is built

- `msp.rs` is all that starts or signals a Muse: `muse serve` in a process group
  of its own, one per session and one, read-only and short-lived, per check of
  the provider list. Only that group is signalled.
- `session/` holds one lock for the state, which upstream calls the event
  permit, and one for the calls that change the session (upstream's
  `commands`).
- talia reads and writes no file of Muse's. An inherited `META_API_KEY` is
  dropped, so that Muse uses its own login; an instance's variable still wins.
  The session is given the thread's MCP token when Muse says it takes servers.

## Proof

- `tests/oracle/rules.mjs`: the catalog, the reasoning effort, how a tool call is
  shown, the approval choices, the version and the usage limits, as upstream's
  own functions answer.
- `data/`: the capabilities and the words about the browser, generated from
  upstream (`tests/oracle/data.mjs`).
- Scenarios 66 (turns), 67 (failures and a restart) and 68 (a title and the
  limits) play the same against upstream and talia with the scripted agent.
  Nothing was tried with a real Muse.
  In 67 one event is left out where a session is opened anew (`toldAsOpened`):
  whether the run hears it open is chance on both sides.

## Missing

- A try with a real, signed-in `muse`.
