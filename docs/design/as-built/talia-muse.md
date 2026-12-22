# talia-muse

Muse Code as a provider: `provider-muse/src` (`driver.ts`, `adapter.ts`,
`status.ts`, `modelCatalog.ts`) on top of `muse serve`, which speaks JSON-RPC
2.0 over its standard input and output. `MuseFeature` registers it. The scripted
agent is `parity/fake-muse`; scenario 66.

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
- What upstream has not, talia has not: no rollback, no fork, no plan mode.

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
  shown, the approval choices, the version and the usage limit, as upstream's
  own functions answer.
- `data/`: the capabilities and the words about the browser, generated from
  upstream (`tests/oracle/data.mjs`).
- Scenario 66 plays the same turns against upstream and talia with the scripted
  agent. Nothing was tried with a real Muse.

## Missing

- Titles, branch names, commit and pull request texts (`textGeneration.ts`).
- Usage limits in the settings (`usageLimits.ts`); `usage/changed` is only used
  to say when a used-up quota is back.
- The usage statistics of Muse's own home (`usage.ts`, `MuseUsageHome.ts`).
- The latest version and the update of `muse` (`maintenance.ts`).
- The variables of a connected device for the session's `muse`
  (`withAgentDeviceEnvironment`).
