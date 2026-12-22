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
- `server.getHostResources`: CPU since the last asking, memory, the free room of
  the disk with the server's files, and the local volumes (`mounts.rs`, checked
  against upstream's parser by `tests/upstream/make-mounts.mjs`).
- `server.getDatabaseStorage` and `server.reclaimDatabaseSpace`, with the
  `databaseStorage` capability. The app only speaks up for a database that cannot
  shrink by itself: talia's can, one that `talia import` brought may not. Upstream
  stops the server, repairs and starts it again; talia has nothing that would start
  it, so it rewrites while running (`talia-store`) and writes wait; it is refused
  while an agent works. The answer comes first, the status follows, and a failure is
  kept in `<state>/reclaim-failed`. The app's dialog still says that the server
  restarts and agents stop: neither happens.
- `server.getTraceDiagnostics` (`traces.rs`, a port of `TraceDiagnostics.ts`):
  what `logs/server.trace.ndjson` and its ten backups add up to.
  `tests/upstream/make-traces.mjs` records upstream's answer for made-up files,
  an unreadable one and none. `talia-server` writes the files. The resource
  monitor and `server.signalProcess` are `talia-telemetry`'s.
- `guestShare.create` answers as upstream without T3 Connect: `disabled` while
  the Labs setting is off, else `connect_unavailable`.
- What talia cannot do, in upstream's form (`unbuilt.rs`,
  `parity/scenarios/39-server-cannot.mjs`): `server.updateServer`, its stream and
  `commitDesktopUpdate` refuse as a server started by hand (talia never replaces
  a binary); the relay client is `missing` and is not installed, for only T3
  Connect would run it.
  Decided, do not start it again: a real `updateServer` needs releases with
  checksums, a restart, a rollback and a version of talia's own, where the app
  sends a T3 one; `scripts/install` updates talia. No desktop app, so no commit.
- `HostMachine`: how loaded the computer is, for `t3_environment_read`.
- Keep awake (`keep_awake.rs`, upstream's `KeepAwake.ts` with its query): while a
  run goes, background work is pending or a watched pull request's checks run, and
  the setting is on, a `systemd-inhibit` (macOS `caffeinate`, WSL a PowerShell)
  holds sleep off, and for a minute after. It runs in a group of its own, which is
  ended on release; if the server dies it ends by itself within 5 s. A machine
  without an inhibitor is asked ever less often, up to every 10 minutes. Tests and
  walks have a scripted `systemd-inhibit`; no real one was run for talia, and
  macOS and WSL are not tried. Windows is not built: talia does not run there.

## Missing

- Guest links, on purpose: they live on the host T3 Connect serves, which talia
  does not have, so nothing of `apps/server/src/guest` is built.
- Trace records hold one span for each call and no log lines, so the page's
  warnings and errors stay empty; upstream also traces what happens inside a call.
- Linux only: elsewhere process diagnostics say so and host resources fail.

- Icons of servers with an address: upstream fetches them from the network.
- A broken JSON file names no server; upstream's parser takes what it can read of one.
- Adding a found server copies it into the settings, as in upstream, but nothing in
  talia hands the settings' `mcpServers` to an agent yet.

## Proof

`tests/upstream/record.sh` lays `inputs.json` out below a temporary home, asks
upstream's server and keeps the answer; `cargo test` asks talia the same and
compares it as text.
