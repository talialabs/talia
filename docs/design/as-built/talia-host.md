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
- `server.getDatabaseStorage`, with the `databaseStorage` capability. The app only
  speaks up for a database that cannot shrink by itself, and talia's can.
- The rest of the diagnostics page as placeholders: what upstream says when its
  resource monitor is not available and it has no trace files, with talia's own
  reason in the error fields. `server.signalProcess` refuses and names `kill`.

## Missing

- A resource monitor: no live process tree, no histories, no power state. The page's
  tree keeps upstream's "Waiting for the native process monitor." under its
  "Unavailable" badge, as upstream does with no monitor.
- Trace files, so the trace section is empty.
- Signalling a process.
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
