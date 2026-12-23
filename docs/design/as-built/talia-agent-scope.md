# talia-agent-scope

Agents on Linux in scopes of the user's systemd (`process/agentScope.ts`, `packages/shared/src/AgentScope.ts`):
all agents together have a limit on their memory, an agent that runs out of it says so, and nothing it started
outlives it. **On**, on Linux, unless `TALIA_AGENT_SCOPES` is set to something else than `1`: `0` or empty turn
it off, another value too, with a warning. Upstream has no switch and no setting. No automatic test reaches the
real systemd: they set the variable empty (`.cargo/config.toml`, and what starts a talia past cargo, which
`talia-source-rules/tests/it/scopes.rs` looks for) and use two scripts (`src/scripted.sh`) in a folder that is the
whole `PATH`. The real systemd was tried on Ubuntu 24.04.

## What exists

- `AgentScopes` is what other crates call. `wrap(Launch)` gives the command to start, `stop_after(unit, gone)`
  ends what the agent left, `oom_killed(thread)`, `kill(thread)`, `clear(thread)`, `groups()`. While it is off
  (`AgentScopes::default()`) all of them answer at once; no program is looked for, no record written.
- `AgentScopeFeature` is first in the list of features: started before anything recovers threads, ended after
  all agents. A command that runs without a server (`talia project add`) leaves it out, as upstream builds it in
  the server only.
- `end.rs` holds everything that stops, kills or resets. `Ender::end` is the one place that asks `systemctl` for
  it, `Ender::kill_group` the one that writes `cgroup.kill`; both refuse every name but
  `talia-<agent>-<8 hex>.scope` and `app-talia-agents-<12 hex>.slice` (`names::may_end`, `tests/it/names.rs`).
- Every agent that serves a thread starts through it: Claude, Codex and OpenCode (each one process for many
  threads: `shared`, no thread), Pi, Muse, and as `acp` the agents of `talia-acp` (fx, Kiro, Antigravity, the ACP
  registry), wrapped in `talia-acp/src/session/open.rs`. Short-lived starts are not wrapped:
  versions, models and sign-in states, and text generation. For Pi and Muse upstream has it so too; its short
  starts of ACP agents, Kiro's among them, are in scopes without a thread, and here have no memory limit.
- Terminals (`terminal`, no thread) and the preview's browser (`preview-browser`), as upstream. Nothing stops a
  terminal's scope: it ends with its last process. It lies in `app-talia-agents.slice` itself, not in the slice of
  the state directory, so the clean-up at the next start cannot reach it, and no thread owns it, so a force stop
  cannot either (`leftovers::terminals_that_survive_are_in_another_slice`). The browser's is in that slice: it ends
  with the browser, and one that a killed server left is stopped at the next start. The browser of one picture
  (`talia-preview/src/render`) has none, as upstream's.
- What somebody left running in a terminal is treated as without scopes: closing it ends the processes of its
  session but for those that ignore the hang-up (`nohup`) or have a session of their own, and no scope is stopped
  (`talia-terminal/tests/it/scope.rs`).
- Asked by `talia-run` ("Killed: out of memory."), `talia-sessions` (`clear` before a thread gets another agent),
  `talia-cmd-control` (force stop) and `talia-host` (`groups()`: what the agents use, for the host's pressure).
- `groups()` is `None` once the slice's folder is gone, as after the end of the user's manager: `talia-host` then
  reads everything as without scopes. While the slice is there, an agent that got no scope is found by its process
  outside the slice, and the limit of the server's own group counts as long as such an agent, a terminal or the
  browser runs there. Upstream has no agent without a scope, so it does neither.

## Leftovers of an earlier server

An agent outlives a server that was killed. The next one stops the slice of its own state directory, and only
if a record says that an earlier server had it and every one that has a record is seen to be gone. Each leaves a
record (process, its start time, boot, process namespace, slice) in `<state>/agent-scopes/` and in
`$XDG_RUNTIME_DIR/talia/agent-scopes/<slice>/`, which it does not remove itself, so a server that is slow to end
still counts. A record that names another slice (a copy of a data folder) counts for nothing, as upstream skips
records of another state folder or host name. Nor does one of another process namespace that is only in the data
folder: a container or WSL distribution that was started again keeps the boot id and gets a new namespace and runtime
directory. Upstream judges it by its process id. Nothing is stopped when a record cannot be read, names a living
process or is of another namespace and in the runtime directory, or when the new server itself runs inside the slice. With no record at all, the slice is left, and one
warning says how many agents run there and how to end them: the slice's name is made of the state directory's
path alone, so they can be those of a server whose folder was moved away. The copy in the runtime directory
stays when the folder goes; without it, a second start on the new folder would take the first one's record as
proof. If this server cannot leave its own record, scopes stay off. What may survive a restart (`survives_restart`: terminals) is in
the slice of all servers, which is never stopped.

## When systemd does not answer

One limit for everything at the server's start (15 s, then scopes are off until the next start), one for what an
agent, a terminal or the browser waits for before it starts (5 s, then it starts without a scope; upstream gives a
terminal 15 s and then fails to open it), one for the looks at a scope that ended (5 s). Not covered: the
`systemd-run` that becomes the agent. It asks right after the short scope was made. If systemd fails or hangs
just then, the agent does not start: its process ends with `systemd-run`'s message, or waits, as upstream's.
Nothing takes over from it: the agent has to keep its process id, and a second start beside it could run the
agent twice.

Nothing here has systemd load its units again (`daemon-reload`, `revert`, `enable`), which would switch off what
systemd-oomd watches for the user; `set-property --runtime` does not. A test holds the list of verbs that are used.

## Known, and as upstream

- A program in a terminal that is killed for its memory takes the whole terminal with it (`OOMPolicy=stop`), but no
  other terminal. A terminal whose processes were told to stay goes on after the end of the server also where a
  service manager ends everything in the server's own group.
- Terminals are not among the "heaviest agents" of the memory and CPU warning while scopes are on; without scopes
  they are. Their memory counts in the slice's pressure all the same.
- The shell in front of `systemd-run` drops variables whose names are no shell identifiers, such as the exported
  functions of bash (`BASH_FUNC_name%%`), where `/bin/sh` is `dash`.
- A container of an agent that reaches its *own* memory limit counts as the scope's (`OOMPolicy=stop`): the whole
  agent ends with "Killed: out of memory.".
- Force stop kills the agent before it ends the turn in the records. If the end of the agent is stored first, the
  run reads "failed" and not "interrupted" (`ThreadManagementService.ts:1865`, and nothing in
  `ProviderEventIngestor.ts` waits for the lock either). `first_turn/scopes.rs` forces that order.
- A server in a container that shares the runtime directory with one outside: neither can judge the other's process
  id, so leftovers are never stopped while such a record of the same boot is there, also once its server is gone.

## Proof

`tests/upstream/record.sh` runs upstream's own `AgentScope` under Node on `scenarios.json` with scripted
`systemd-run` and `systemctl`; `tests/expected/scopes.json` holds its answers and every call it made. The Rust
runs the same scenarios with the same scripts, and only the names may differ. `tests/it/leftovers.rs` and
`off.rs` test what is talia's own. In `talia-server`, `first_turn/scopes.rs` runs the whole server. With the switch
off, `turned_off_*` in `talia-terminal` and `talia-preview` look at the process itself: started directly, with the same
arguments, and the scripts not called; `talia-host` then reads the agents from their processes.

## Different from upstream on purpose

- Names: `app-talia.slice`, `app-talia-agents.slice`, `talia-….scope`. With T3 Code on the same machine each has
  a limit of its own (all memory but 4 GB, or three quarters), so both together are not limited to that.
- Every launch first makes a short scope around `true`, so that an agent starts without a scope when systemd
  has gone away in the meantime. Upstream's agent then fails.
- Without systemd a program starts exactly as before; upstream still raises its OOM score through a shell. A
  server with a negative score (`talia service protect`) takes 100 instead when scopes are off, because agents
  would have the same. An agent that systemd makes no scope for gives itself 300 when the server's is negative.
- When scopes are on, `agent-scopes/on` holds the server's process id and start, for `talia service protect`. An
  earlier version wrote `part` behind them, because its terminals and the preview's browser had no scopes: `protect`
  refuses then.
- The preview's browser gets `DBUS_SESSION_BUS_ADDRESS=disabled:` in its scope. Chrome asks the user's systemd for
  `app-org.chromium.Chromium-<pid>.scope` a second after its start and moves itself there, out of its scope and the
  limit. Seen in the trial; upstream does not prevent it. A Chrome that somebody starts in
  a terminal still does that (seen), and so will an agent's. That one has no limit then, and ends with the agent
  only if talia finds it by the variable that marks what an agent started.
- Without a record of a dead server nothing is stopped (above); upstream stops the slice then.
- An agent or terminal whose environment has an `XDG_RUNTIME_DIR` or `DBUS_SESSION_BUS_ADDRESS` other than the
  server's starts without a scope: the check before it runs with the server's.
- It can be turned off. Agents and terminals get `TALIA_AGENT_SCOPES` only where it turns scopes off, so that
  "off" holds for what is started in there too. Otherwise a talia started there has scopes on, as upstream, in the
  slice of its own data folder; neither it nor the one around it touches the other's (`tests/it/others.rs`).
- With cgroups v1 there are no scopes: talia could neither read their counters nor end them by `cgroup.kill`.
- Every scope has a description (`talia-claude`). Without one `systemd-run` puts the whole command line there and
  systemd writes it to the journal; Claude's has the user's settings in it, with any key in their `env`.
- The control group that is killed has to end in the scope's name.
- The memory of the machine not known: scopes are off.

## Missing

- `$` in arguments: systemd 255 does not expand it for scopes, a later release will. `--expand-environment=no` keeps
  it as it is, but older ones do not know the option, so it has to be probed first.
- While some agents have scopes and others got none, the disk's pressure is the slice's only.
- A scope or a score of its own for `git`: only beside a protected server it gets 300, within two seconds, as
  everything there (`docs/design/as-built/talia-service.md`). Cursor and the service of OpenCode 2, which upstream wraps too, talia does not have.
- A `claude` that is a script of JavaScript, which `node` or `bun` runs, is not wrapped, as upstream's.
- Keeping a session while a server that its agent started still listens.

## To try on a real systemd

`docs/design/agent-scopes-trial.md` has the steps and what was seen, `crates/talia-service/tests/trial/run-protect`
does them on a machine to throw away.

## Another agent

Pattern (`talia-claude/src/session/open.rs`): `Want<AgentScopes>` in the feature, `wrap` before the start,
`stop_after(unit, gone)` behind it, a test with `Scripted` as the whole `PATH`. The marks in the environment stay.
