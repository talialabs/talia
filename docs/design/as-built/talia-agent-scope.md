# talia-agent-scope

Agents on Linux in scopes of the user's systemd (`process/agentScope.ts`, `packages/shared/src/AgentScope.ts`):
all agents together have a limit on their memory, an agent that runs out of it says so, and nothing it started
outlives it. **Off** unless the server has `TALIA_AGENT_SCOPES=1`, and never tried on a real systemd: every test
uses two scripts (`src/scripted.sh`) in a folder that is the whole `PATH`.

## What exists

- `AgentScopes` is what other crates call. `wrap(Launch)` gives the command to start, `stop_after(unit, gone)`
  ends what the agent left, `oom_killed(thread)`, `kill(thread)`, `clear(thread)`, `groups()`. While it is off
  (`AgentScopes::default()`) all of them answer at once; no program is looked for, no record written.
- `AgentScopeFeature` is first in the list of features: started before anything recovers threads, ended after
  all agents.
- `end.rs` holds everything that stops, kills or resets. `Ender::end` is the one place that asks `systemctl` for
  it, `Ender::kill_group` the one that writes `cgroup.kill`; both refuse every name but
  `talia-<agent>-<8 hex>.scope` and `app-talia-agents-<12 hex>.slice` (`names::may_end`, `tests/it/names.rs`).
- Every agent that serves a thread starts through it: Claude, Codex and OpenCode (each one process for many
  threads: `shared`, no thread), Pi, Muse, and as `acp` the agents of `talia-acp` (fx, Kiro, Antigravity, the ACP
  registry), wrapped in `talia-acp/src/session/open.rs`. Short-lived starts are not wrapped:
  versions, models and sign-in states, and text generation. For Pi and Muse upstream has it so too; its short
  starts of ACP agents, Kiro's among them, are in scopes without a thread, and here have no memory limit.
- Asked by `talia-run` ("Killed: out of memory."), `talia-sessions` (`clear` before a thread gets another agent)
  and `talia-cmd-control` (force stop).

## Leftovers of an earlier server

An agent outlives a server that was killed. The next one stops the slice of its own state directory, and only
if every server that ever had the directory is seen to be gone. Each leaves a record in
`<state>/agent-scopes/` (process, its start time, boot, process namespace) that it does not remove itself, so a
server that is slow to end still counts. Nothing is stopped when a record cannot be read, names a living process
or one in another container, or when the new server itself runs inside the slice. If this server cannot leave its
own record, scopes stay off. What may survive a restart (`survives_restart`, terminals; nobody uses it yet) is in
the slice of all servers, which is never stopped.

## When systemd does not answer

One limit for everything at the server's start (15 s, then scopes are off until the next start), one for what an
agent waits for before it starts (5 s, then it starts without a scope), one for the looks at a scope that ended
(5 s). Not covered: the `systemd-run` that becomes the agent. It asks again right after the short scope was made,
and if systemd hangs just then, the agent does not start, as upstream's. Nothing can take over from it: the agent
has to keep its process id.

Nothing here has systemd load its units again (`daemon-reload`, `revert`, `enable`), which would switch off what
systemd-oomd watches for the user; `set-property --runtime` does not. A test holds the list of verbs that are used.

## Known, and as upstream

- A container of an agent that reaches its *own* memory limit counts as the scope's (`OOMPolicy=stop`): the whole
  agent ends with "Killed: out of memory.".
- Force stop kills the agent before it ends the turn in the records. If the end of the agent is stored first, the
  run reads "failed" and not "interrupted" (`ThreadManagementService.ts:1865`, and nothing in
  `ProviderEventIngestor.ts` waits for the lock either). `first_turn/scopes.rs` forces that order.
- A server in a container that shares the state folder *and* the user's systemd with one outside: neither can judge
  the other's process id, so leftovers are never stopped while such a record of the same boot is there.

## Proof

`tests/upstream/record.sh` runs upstream's own `AgentScope` under Node on `scenarios.json` with scripted
`systemd-run` and `systemctl`; `tests/expected/scopes.json` holds its answers and every call it made. The Rust
runs the same scenarios with the same scripts, and only the names may differ. `tests/it/leftovers.rs` and
`off.rs` test what is talia's own. In `talia-server`, `first_turn/scopes.rs` runs the whole server.

## Different from upstream on purpose

- Names: `app-talia.slice`, `app-talia-agents.slice`, `talia-….scope`. With T3 Code on the same machine each has
  a limit of its own (all memory but 4 GB, or three quarters), so both together are not limited to that.
- Every launch first makes a short scope around `true`, so that an agent starts without a scope when systemd
  has gone away in the meantime. Upstream's agent then fails.
- Without systemd a program starts exactly as before; upstream still raises its OOM score through a shell. A
  server with a negative score (`talia service protect`) takes 100 instead when scopes are off, because agents
  would have the same. An agent that systemd makes no scope for gives itself 300 when the server's is negative.
- When scopes are on, `agent-scopes/on` holds the server's process id and start, and `part` while terminals and
  the preview's browser start without one: `protect` refuses then, because they would have the server's score.
  **When both start through `wrap`, take out `PART` in `owner.rs`.**
- No agent and no terminal gets `TALIA_AGENT_SCOPES`, in a scope or not: a talia started there has it off.
- Every scope has a description (`talia-claude`). Without one `systemd-run` puts the whole command line there and
  systemd writes it to the journal; Claude's has the user's settings in it, with any key in their `env`.
- The control group that is killed has to end in the scope's name.
- The memory of the machine not known: scopes are off.

## Missing

- Terminals, the preview's browser and the resource view: see the last section. Also the raised OOM score of `git`.
- A `claude` that is a script of JavaScript, which `node` or `bun` runs, is not wrapped.
- Keeping a session while a server that its agent started still listens.

## To try on a real systemd

`docs/design/agent-scopes-trial.md` has the steps.

## What the rest needs

Pattern (`talia-claude/src/session/open.rs`): `Want<AgentScopes>` in the feature, `wrap` before the start,
`stop_after(unit, gone)` behind it, a test with `Scripted` as the whole `PATH`. The marks in the environment stay.
- Terminals: name `terminal`, `survives_restart: true`, no thread, no stop.
- Preview browser: name `preview-browser`; `talia-preview/src/chrome/launch.rs` can start the wrapped command.
- Resource view: `groups()` for `HostResources.ts:1083`, in `talia-host/src/pressure`.
