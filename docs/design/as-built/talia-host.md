# talia-host

`HostFeature` answers what the app asks about the machine the server runs on.
The environment and home are handed in (`Machine`), so tests use a temporary one.

## What exists

- `tools.agentMcpServers`: the servers in the config files of Claude (each enabled
  instance, `homePath` or `CLAUDE_CONFIG_DIR` moving it), Codex, Grok Build, Kiro,
  Antigravity and fx, as upstream's `AgentMcpServers.ts` lists them. Read only, and
  no agent is run.
- `server.getProcessDiagnostics`: the processes below the server, read from `/proc`
  when asked and named as upstream's monitor names them (never by command line).
- `server.getHostResources`: CPU since the last asking, memory, and the disk the
  state is on.
- `server.getDatabaseStorage` and `server.reclaimDatabaseSpace`, with the
  `databaseStorage` capability. The app only speaks up for a database that cannot
  shrink by itself: talia's can, one that `talia import` brought may not. Upstream
  stops the server, repairs and starts it again; talia has nothing that would start
  it, so it rewrites while running (`talia-store`) and writes wait; it is refused
  while an agent works. The answer comes first, the status follows, and a failure is
  kept in `<state>/reclaim-failed`. The app's dialog still says that the server
  restarts and agents stop: neither happens.
- The trace section of the diagnostics page as a placeholder: what upstream says
  when it has no trace files, with talia's own reason in the error fields. The
  resource monitor and `server.signalProcess` are `talia-telemetry`'s.
- `guestShare.create` answers as upstream without T3 Connect: `disabled` while
  the Labs setting is off, else `connect_unavailable`.
- `HostMachine`: how loaded the computer is, for `t3_environment_read`.

## Missing

- Guest links, on purpose: they live on the host T3 Connect serves, which talia
  does not have, so nothing of `apps/server/src/guest` is built.
- Trace files, so the trace section is empty.
- Linux only: elsewhere process diagnostics say so and host resources fail.
- Only one disk is named.

- Icons of servers with an address: upstream fetches them from the network.
- A broken JSON file names no server; upstream's parser takes what it can read of one.
- Adding a found server copies it into the settings, as in upstream, but nothing in
  talia hands the settings' `mcpServers` to an agent yet.

## Proof

`tests/upstream/record.sh` lays `inputs.json` out below a temporary home, asks
upstream's server and keeps the answer; `cargo test` asks talia the same and
compares it as text.
