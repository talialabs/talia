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
  answers, `tests/it/agents.rs` replays them. A deleted or archived thread's claims are
  released by the effect `terminal.cleanup`, which `talia-terminal` runs and tries again while a
  release fails (`ThreadDeviceClaims`); the devices stay booted and a billed session runs on to
  its limit, as upstream's does.

- Another machine as a host over SSH (`src/ssh/`): the hosts of the `deviceHosts` setting, added,
  replaced and stopped as it changes; `device.testHost`; the hub and agent daemon started there
  by upstream's `sshDevice.raw.cjs` (copied as `ssh/sshDevice.cjs`) and reached through ports
  `ssh` forwards to loopback; reconnecting when `ssh` leaves or the hub stops answering.
  `tests/upstream/record-ssh.sh` records upstream's `ssh` arguments, script digests, errors and
  which hosts it takes for this machine.
- When a client saves `deviceHosts`, the ones that are this machine are dropped before the
  settings are written (`talia-kernel`'s `DeviceHostFilter`, which `talia-settings` asks).
- Checking a credential before a host is saved: `device.easAccount` (`expo.rs`: a saved token,
  `EXPO_TOKEN` or the `eas login` session, then Expo's account query) and
  `device.simlockIdentity` (`accounts.rs`). `tests/upstream/record-accounts.sh` records them.
- A Simlock gateway as a host (`src/simlock/`, upstream's `SimlockDeviceHost.ts`): the models the
  pool can lease and its enrolled phones, leasing on open, renewing, returning on shutdown, on
  the longest lease time and when the server stops, screenshots and agents through `agent-device`
  on this machine, and the picture and input proxied to the gateway. `configured.rs` adds and
  drops the hosts as the settings change. Its tests are upstream's, on a fake gateway and a
  scripted `agent-device`; `tests/it/simlock.rs` lists, opens and returns a lease by the calls.
  Its answers are not recorded from upstream.
- An Expo account as a host (`src/eas/`, upstream's `EasDeviceHost.ts` and `easProjectId.ts`):
  an iPhone and an Android simulator are listed, opening one starts a session that bills the
  account under the host's project or the one the thread's app names, its screen and input go to
  the session's preview host and agents to the session's daemon, and `device.shutdown`, removing
  or changing the host, switching device support off and stopping the server end it. A server
  that dies leaves a record (`<state>/device/eas/<host>.json`). As upstream, the next one stops
  what it names at its first use of devices or at a normal stop, not at its start; until then
  Expo's idle and run limits bound it, and the record of a host removed while no server ran is
  never read. Also as upstream (known): switching device support off between an open's listing
  and its create leaves a session nothing lists, until those limits or the server's stop.
  `tests/upstream/record-eas.sh` records upstream's requests, what it makes of Expo's answers,
  its errors and the project ids it finds; `eas/tests.rs` (upstream's tests and one for each way
  a session ends) and `tests/it/eas.rs` (the panel's calls) run on a fake Expo on loopback.
  Nothing has run against Expo.

Which token goes to which gateway is decided in `accounts.rs` (`token_for`): a saved or this
machine's token only to the address with its own origin, and a saved secret that cannot be read
never replaced by another. Neither error carries anything the other side said, except a role.
`simlock/host.rs` sends a gateway only the token `token_for` picks for it, and writes it in an
`agent-device` config that only the user reads, below `<state>/device/simlock/`. That config and
the one the agents' launchers write for the lease (`<state>/device/hosts/<hash>.json`, also the
user's alone) go with the lease. Copies stay after a crash, and after a stop that runs out of its
30 s while `agent-device close` hangs (the lease then ends at the gateway's limit, and the
`DELETE` fallback may not have run).

The Expo token is read, sent and cut out of errors in `expo.rs`, which sends it to Expo's API
only; a session's preview host and daemon get the tokens Expo issued for them. Sessions are
started and ended in `eas/sessions.rs` only, and `eas/ledger.rs` is the record it keeps of them.

Who can reach a port or another machine is decided in `ssh/` (what is run where, and which
ports are forwarded: nothing is sent to a forwarded port before `ssh` says it holds it, or
after it has left) and in `proxy.rs`: the three lists of paths, the
scope each needs, the headers that pass either way.

Agents: only one whose credential has the `device` capability (the settings and its thread
decide that), and `device_open` and `device_close` only while its run is live. A launcher is
bound to one agent-device session and refuses `connect`, `disconnect`, `auth`, `daemon` and
`device status`; the daemon's token is in a file only the user reads.

Files that install, delete, stop processes or hold tokens: `toolchain.rs` (installs),
`maintenance.rs` with `deviceToolMaintenance.cjs` (upstream's script, run as it is; deletes old
tool versions), `local.rs` (stops a hub or daemon a previous server left), `agent_target.rs`
(writes a daemon's token to a file), `shim.rs` (writes the launchers and removes those of
closed sessions, only below `<state>/device/targets`), `ssh/sshDevice.cjs` (installs, stops
processes and writes tokens on the other machine, below its `~/.t3/device`), `configured.rs`
(removes a dropped host's config file), `simlock/host.rs` (removes a returned lease's
directory), `eas/sessions.rs` (stops sessions at Expo and removes an ended session's config
file).

## Where it differs

- A hub that does not leave within 30 s of `SIGTERM` is killed, so that the server can always
  stop. Upstream waits without end. Deliberate, and stays.
- serve-sim's settings (`/vendor/serve-sim/api`) name the hub's token, which runs commands
  through the hub for whoever has it. Upstream passes it to any reader; here `execToken` is cut
  out, and settings that cannot be shown to lack the token are not passed on. Deliberate, and
  stays.
- A host is this machine when its address can be bound to here, not by listing interfaces; an
  IPv6 link-local address cannot be bound by name, so that one is looked for in the list
  (`getifaddrs`). No test runs that listing, and it was not tried on a Mac.
- A failed command's output also has `hubToken` cut out.
- Stopping the server, or dropping a host, gives up the connect or install in progress, and a
  stop of the helpers is given 30 s in all. Upstream interrupts its reconnect but waits for a
  call's; here an agent's tool call is not ended by the server stopping (`talia-mcp`), so it
  could hold the stop for as long as an install.
- A token that a setting names in a secret provider is read through `SecretReader`
  (`talia-secrets`); one that cannot be read is refused with upstream's message and never
  replaced by another account's.
- A redirect of a Simlock gateway, Expo or a preview host is not followed; upstream's `fetch`
  follows it. `fetch` drops `authorization` and `cookie` when a redirect leaves the origin, but
  not `expo-session`, so following it as upstream does would take an Expo login to whatever
  host the answer names.
- A server that stops gives the sessions at Expo the same 30 s. One not confirmed stopped by
  then is in the record for the next server.
- The config file an agent's launcher has for an Expo session, with its daemon's token, is
  removed with the session.
- A project's config is read for its Expo id only if it is a plain file of at most 768 KiB.
  Upstream reads whatever is there before it measures.
- A hub that exited is 503, and one that takes more than 300 s to start an answer is 500.
- Not changed from upstream: a WebRTC view goes straight from the browser to the hub once its
  offer is answered, so revoking the session does not end a view already set up; and a `dpop`
  query parameter reaches the hub (the `dpop` header does not).

`tests/it/tools.rs` and the unit tests of `toolchain.rs` and `maintenance.rs` are upstream's
startup, install and pruning tests, on a `node` and an `npm` that are scripts (pruning needs a
real `node`, and checks nothing without one).

## Missing

- A walk step with a host over SSH, a Simlock gateway or Expo: nothing has run against a real
  `ssh`, a second machine, a gateway or Expo, and the server has no way to be pointed at a
  fake Expo.
- No launcher for Windows.

## Surprises

- Upstream writes a key whose value is `undefined` as `null` (`hostStatusDetail`,
  `bootingDevices`), and leaves it out when the key was never set.
- `device.detail` on a machine without a toolchain still starts the hub: only `device.list`
  and `device.open` look at the platforms first.
- The proxy compares paths after resolving dot segments, `%2e` ones too.
- serve-sim sends a still screen once; upstream sends the part again after 100 ms so that a
  browser shows it (`still_frame.rs`).
