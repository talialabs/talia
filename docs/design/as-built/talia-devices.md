# talia-devices: phones and simulators

Upstream: `apps/server/src/device` and `packages/contracts/src/device.ts`.

## What exists

- `subscribeDeviceState`, `device.list` (with `inspectOnly`, `updateTool`, `retryHostId`),
  `device.configure`, `device.open`, `device.close`, `device.shutdown`, `device.detail`,
  `device.action`, on this machine.
- This machine as a host: what its toolchain can do, installing the pinned tools with `npm`,
  the device hub on a loopback port (restarted when it dies), the agent-device daemon.
- `tests/upstream/regenerate.sh` runs upstream's service on three faked machines (no tools,
  Android on Linux, iOS on a Mac); `tests/it` replays the calls and compares the answers, every
  published state, the programs run and the requests to the hub.
- `/api/device-hub/*` (`proxy.rs`, `DeviceHubProxy.ts`): pictures over HTTP, the video and input
  sockets and screenshots, so the panel shows a device. Its answers, and what of a request
  reaches the hub, are recorded from upstream's own proxy; `tests/it/proxy.rs` adds what needs a
  real connection (sockets and pictures that end with the session).
- The agents' tools `device_list`, `device_open`, `device_screenshot` and `device_close`
  (`tools.rs`, `service/agent.rs`), with the launcher agents drive a device by (`shim.rs` and
  upstream's `agentDeviceLauncher.mjs`). `tests/upstream/record-tools.sh` records upstream's
  answers, `tests/it/agents.rs` replays them. A deleted or archived thread's sessions close.

Who can reach a port or another machine is decided in `proxy.rs`: the three lists of paths, the
scope each needs, the headers that pass either way.

Agents: only one whose credential has the `device` capability (the settings and its thread
decide that), and `device_open` and `device_close` only while its run is live. A launcher is
bound to one agent-device session and refuses `connect`, `disconnect`, `auth`, `daemon` and
`device status`; the daemon's token is in a file only the user reads.

Files that install, delete, stop processes or hold tokens: `toolchain.rs` (installs),
`maintenance.rs` with `deviceToolMaintenance.cjs` (upstream's script, run as it is; deletes old
tool versions), `local.rs` (stops a hub or daemon a previous server left), `agent_target.rs`
(writes a daemon's token to a file), `shim.rs` (writes the launchers and removes those of
closed sessions, only below `<state>/device/targets`).

## Where it differs

- A hub that does not leave within 30 s of `SIGTERM` is killed, so that the server can always
  stop. Upstream waits without end.
- serve-sim's settings (`/vendor/serve-sim/api`) name the hub's token, which runs commands
  through the hub for whoever has it. Upstream passes it to any reader; here `execToken` is cut
  out, and settings that cannot be shown to lack the token are not passed on.
- A hub that exited is 503, and one that takes more than 300 s to start an answer is 500.
- Not changed from upstream: a WebRTC view goes straight from the browser to the hub once its
  offer is answered, so revoking the session does not end a view already set up; and a `dpop`
  query parameter reaches the hub (the `dpop` header does not).

`tests/it/tools.rs` and the unit tests of `toolchain.rs` and `maintenance.rs` are upstream's
startup, install and pruning tests, on a `node` and an `npm` that are scripts (pruning needs a
real `node`, and checks nothing without one).

## Missing

- Hosts over SSH, EAS and Simlock; `device.testHost`, `device.easAccount`,
  `device.simlockIdentity`.
- No launcher for Windows.
- A project folder handed to `device.open` (only EAS hosts use it).
- A close that fails when a thread is deleted or archived is not tried again (upstream's effect
  worker retries it); the other sessions of the thread still close.

## Surprises

- Upstream writes a key whose value is `undefined` as `null` (`hostStatusDetail`,
  `bootingDevices`), and leaves it out when the key was never set.
- `device.detail` on a machine without a toolchain still starts the hub: only `device.list`
  and `device.open` look at the platforms first.
- The proxy compares paths after resolving dot segments, `%2e` ones too.
- serve-sim sends a still screen once; upstream sends the part again after 100 ms so that a
  browser shows it (`still_frame.rs`).
