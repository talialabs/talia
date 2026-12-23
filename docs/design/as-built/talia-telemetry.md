# talia-telemetry

`TelemetryFeature` answers what every client asks and what the diagnostics page
reads from the machine. It sends nothing anywhere: upstream's `AnalyticsService`,
which posts usage events to its own service, is not ported.

## What exists

| Call | What it does |
| --- | --- |
| `server.reportClientActivity` | Keeps each tab's report for its time to live, at most until its socket closes. The scan for local servers runs only while somebody looks. |
| `server.getProviderRuntimeModeLimits` | The permission modes a Claude account's settings files rule out for a folder; for a thread's worktree that is gone, for its project's. |
| `subscribeDiscoveredLocalServers` | Web servers that a terminal or an agent of this server started, and configured addresses. |
| `preview.stopLocalServer` | Ends such a server's process group (`servers/stop.rs`). |
| `subscribeResourceTelemetry`, `server.getResourceTelemetryHistory`, `server.getProcessResourceHistory`, `server.retryResourceTelemetry` | The monitor (`monitor/`). |
| `server.signalProcess` | Signals one process below the server (`signal.rs`). |
| `server.checkOtlpEndpoint` | One empty OTLP export to the address the person typed (`otlp.rs`). |
| `server.getNpmRelease` | A release of upstream's `t3` package, from `npm view` or the registry (`npm.rs`). |
| `server.listTextGeneratorModels` | The models of the API a text generator is set up for, and a test of it (`generators.rs`). |

The `ModelApis` port (`generators/writing.rs`) asks a generator for the titles,
branch names, commit messages, pull request texts and transcript cleanups that
its model is chosen for; `talia-launch` calls it.

The capabilities `otlpEndpointCheck`, `npmReleaseLookup` and, everywhere but on
Windows, `localServerStop` are announced.

Before an agent's command is stopped this way, the CLI that started it is told
(`talia_kernel::CommandStops`, today Codex): the command's end asks for no turn.

The same scan answers `talia_kernel::AgentServers` (upstream's `hasAgentServerForThreads`): whether an agent
of one of these threads has a listener, with every owner asked anew. The sessions ask before they end.

## What sends a key

`generators.rs`: only to the address of the API itself, a saved key only to the
address it was saved for, and no redirect is followed.

## What ends processes

- `signal.rs`: never the server itself; only a process that a reading taken for
  the call finds below it, with the start time the page showed.
- `servers/stop.rs`: only a listed server that a fresh scan still gives to the
  same pid and port, and never a group that holds part of this server. `SIGTERM`,
  and `SIGKILL` after three seconds.

## The monitor

- No sidecar: the server reads `/proc` itself, once a second, while somebody
  subscribes. Elsewhere it reads through `sysinfo`, as upstream's sidecar does.
- It keeps an hour of readings, at most 3600 of them or 20000 process entries.
- Names, never command lines.
- A process without a reading in the last half minute shows its average since the
  monitor last saw it, which is at latest when the server started. A process
  never seen before shows 0 %. Both are what `sysinfo` in upstream's sidecar says.
- A retry empties the history. Upstream accepts a retry only when its sidecar is
  gone, and the next one starts with none (`NativeTelemetryClient.ts`).

## Missing, and where it differs

- macOS is built the same way and is not tested.
- No host power state: upstream's server learns battery, lock, sleep and heat
  only from its desktop app, so "pause on battery" and "when locked" are the
  desktop app's. Also no desktop processes, and no attribution to a provider or a terminal: every process below
  the server is a `server-child`. Upstream's collector does not produce
  `provider-root` or `terminal-root` either.
- A text generator's key that names a secret provider is read through
  `SecretReader` when the API is asked, and only then.
- talia exports no telemetry, so `checkOtlpEndpoint` only tries the address.
- `agentFeedback.answerRequest` is not built (`homeWidgets.*` is in talia-widgets).
  `server.checkSecretSource` is talia-settings'.

## Surprises

- `node` calls its main thread `node-MainThread`, and that is the name shown.
- Upstream's `refresh` before a signal writes the reading into the history and
  sends it to subscribers; so does this.

## Proof

`tests/oracle/regenerate.sh` records, under upstream's code: the answers of its
running server (`calls.mjs`), its tree, sums and histories over made-up readings
(`monitor.mjs`), each answer of `signal` (`signal.mjs`), and the endpoint check,
the npm lookup and the model lists against local servers (`otlp.mjs`, `npm.mjs`,
`generators.mjs`). `cargo test` compares
with the recordings. The walk step "a server in a terminal, and the diagnostics
page" stops a server and ends a command from the unmodified web app.
