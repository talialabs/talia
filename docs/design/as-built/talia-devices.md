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

Files that install, delete, stop processes or hold tokens: `toolchain.rs` (installs),
`maintenance.rs` with `deviceToolMaintenance.cjs` (upstream's script, run as it is; deletes old
tool versions), `local.rs` (stops a hub or daemon a previous server left), `agent_target.rs`
(writes a daemon's token to a file).

## Where it differs

- A hub that does not leave within 30 s of `SIGTERM` is killed, so that the server can always
  stop. Upstream waits without end.

`tests/it/tools.rs` and the unit tests of `toolchain.rs` and `maintenance.rs` are upstream's
startup, install and pruning tests, on a `node` and an `npm` that are scripts (pruning needs a
real `node`, and checks nothing without one).

## Missing

- The hub proxy (`/api/device-hub/*`), so the panel has no picture yet.
- Hosts over SSH, EAS and Simlock; `device.testHost`, `device.easAccount`,
  `device.simlockIdentity`.
- The agents' `device_*` tools and agent-device launchers.
- Closing a deleted thread's devices.
- A project folder handed to `device.open` (only EAS hosts use it).

## Surprises

- Upstream writes a key whose value is `undefined` as `null` (`hostStatusDetail`,
  `bootingDevices`), and leaves it out when the key was never set.
- `device.detail` on a machine without a toolchain still starts the hub: only `device.list`
  and `device.open` look at the platforms first.
