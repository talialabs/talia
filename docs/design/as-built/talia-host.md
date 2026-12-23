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
  On a Mac through `talia-telemetry`'s port of that monitor's collection.
- `server.getHostResources`: CPU over 200 ms, memory, the free room of the disk
  with the server's files, and the local volumes. An answer holds for 5 s, as in
  upstream (`tests/upstream/make-load.mjs`). The volumes (`mounts.rs`) are checked
  against upstream's parser by `tests/upstream/make-mounts.mjs`.
  In a container or a service with limits the processors and the memory are those
  of the cgroup's `cpu.max` and `memory.max` (`limits.rs`; version 2 only, as
  upstream). On a Mac (`mac.rs`): `vm_stat`, `sysctl`, `/sbin/mount` and the
  system's count of busy processors. `tests/upstream/make-resources.mjs` records
  upstream's answers for made-up Linux machines and a Mac. No Mac was used by
  hand, and no real container.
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
- `lastEventLoopStall` (`stalls.rs`, `EventLoopMonitor.ts`): a timer on the
  async runtime that comes five seconds late is in the config for five minutes,
  so the app says why the server was away. No stall log file.
- What talia cannot do, in upstream's form (`unbuilt.rs`,
  `parity/scenarios/39-server-cannot.mjs`): `server.updateServer`, its stream and
  `commitDesktopUpdate` refuse as a server started by hand (talia never replaces
  a binary).
  Decided, do not start it again: a real `updateServer` needs releases with
  checksums, a restart, a rollback and a version of talia's own, where the app
  sends a T3 one; `scripts/install` updates talia. No desktop app, so no commit.
- Keep awake (`keep_awake.rs`, upstream's `KeepAwake.ts` with its query): while a
  run goes, background work is pending or a watched pull request's checks run, and
  the setting is on, a `systemd-inhibit` (macOS `caffeinate`, WSL a PowerShell)
  holds sleep off, and for a minute after. It runs in a group of its own, which is
  ended on release; if the server dies it ends by itself within 5 s. A machine
  without an inhibitor is asked ever less often, up to every 10 minutes. Tests and
  walks have a scripted `systemd-inhibit`; no real one was run for talia, and
  macOS and WSL are not tried. Windows is not built: talia does not run there.
- `hostPressureUpdated` of `subscribeServerConfig` with the `hostPressure`
  capability (`pressure/`, a port of the pressure half of `HostResources.ts`):
  one sampler every five seconds while somebody listens, none otherwise.
  With agent scopes on (`talia-agent-scope`) each agent is read from its scope and
  the agents' slice counts for memory and disk, as upstream has it.
  An agent that systemd gave no scope is read by its process beside them, and the limit of the server's own group
  then counts too. Scopes are off by default; then `pressure/agents.rs` follows the processes below the server and tells an agent
  by what talia put in its environment (`/proc/<pid>/task/*/children`, `stat`,
  `environ`; no command line). Memory is the sum of resident sets, without the
  page cache a cgroup counts; a shared Codex app-server has no thread.
  `tests/upstream/make-pressure.mjs` records upstream's stream for made-up
  machines. `TALIA_PRESSURE_ROOT` puts a folder in place of `/` for the walk.
- `HostMachine`: how loaded the computer is, for `t3_environment_read`, with
  the levels of the same sampler.
- OTLP export of traces, metrics and logs (`export/`, `otelEnvironment.ts`,
  `cli/config.ts`): the `OTEL_*` variables, `T3CODE_OTLP_*` and the saved
  addresses, read once at start; `http/json` and `http/protobuf`; upstream's
  batching, retries and pause; `observability` in the config, addresses
  redacted. Only what `talia.log` and the trace file hold goes out, without
  secrets. `export/send.rs` sends the exporters' requests, and the one other
  place the headers go is the check of the running address
  (`server.checkOtlpEndpoint`, `talia-telemetry`, as upstream's). `service.name`
  and `service.namespace` are upstream's, so a collector's dashboards keep
  working; the SDK names itself talia. As upstream, a `T3CODE_OTLP_*` setting
  that cannot be read stops the start (without quoting it: upstream quotes a
  broken header pair), and a saved address is read at start only.
- The web app's spans (`export/browser.rs`, `POST /api/observability/v1/traces`):
  the trace file gets the records upstream's decoder makes of them, and the
  batch goes to the traces collector as it came, once, at most four at a time.
  The config says `browserTraceUpload`. Batches are read one at a time and at
  most eight are held (one more is answered 429), and each record is made as it
  is written; upstream has no such bounds.
- Metrics: all of upstream's but the heap, by name, description, kind, unit and
  attributes. Features say what happened through `talia_prims::meter`; only
  `export/metrics.rs` keeps it, and only when metrics are exported.
  `export/sample.rs` reads the server itself every 30 s, and
  `talia-telemetry` (`monitor/groups.rs`) its process groups every minute.
  What differs, and why:
  - A collector that answers with a redirect is not followed, so nothing
    reaches it; upstream's `fetch` follows.
  - `t3_server_heap_used_bytes` is not sent: there is no JavaScript heap.
  - The event loop's two are tokio's workers: how busy they were, and how late a
    one second timer came.
  - `t3_webhook_held_delay` and the source `relay` never happen: there is no
    relay (a body refused before it is read is labelled by its header, as
    upstream does).
  - The process groups `electron` and `resource-monitor` never appear: there is
    no desktop app and no sidecar.

## Missing

- Upstream also traces what happens inside a call; `talia-server` writes one
  span for a call, with what was logged while answering it, and a record of its
  own for a warning from elsewhere (`tracefile.rs`).
- The warning is for Linux: macOS has upstream's own path through its monitor.

- Icons of servers with an address: upstream fetches them from the network.
- A broken JSON file names no server; upstream's parser takes what it can read of one.
- Adding a found server copies it into the settings, as in upstream, but nothing in
  talia hands the settings' `mcpServers` to an agent yet.
- No collector address from a desktop bootstrap: talia has no desktop app and
  does not take `--bootstrap-fd`.
- An `OTEL_*` variable is read as upstream reads it; a blank `T3CODE_OTLP_*_URL`
  counts as unset, where upstream would try to send to it.

## Proof

`tests/upstream/record.sh` lays `inputs.json` out below a temporary home, asks
upstream's server and keeps the answer; `cargo test` asks talia the same and
compares it as text.
`tests/upstream/make-export.mjs` records where upstream exports for the
environments of `export.json`, which of its own settings it refuses, its
protobuf bytes and what it records of the web app's spans; the sender is tried
against a collector on the loopback address.
