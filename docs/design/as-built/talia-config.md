# talia-config

`ConfigFeature` registers `subscribeServerConfig`, `server.getConfig`,
`server.probe` and `subscribeServerLifecycle`, and advertises `connectionProbe`.
It needs `ServerOptions`, `Env` and `Environment` (from `talia-web`).

## Discovery (`src/discovery/`)

`directEndpoints` and `remoteOpenTargets`, as upstream finds them
(`DirectEndpoints.ts`, `RemoteOpenTargets.ts`): interfaces through
`getifaddrs`, `tailscale status`/`debug prefs`, a connect to port 22. Addresses
are only told. `ConfigFeature::private_network_only` is for `--lan`: a cloud
machine then offers only its tailnet address. A stream sends the SSH targets
after the first snapshot when they are not known yet. A direct connection is
told files may be 2 GiB (`ClientSession::direct_route`). The address another
part publishes the server under (`ServedAddress`) is appended to
`directEndpoints`, and a stream sends the list again when it changes. While it
is at the server's own port, the plain tailnet addresses are left out: Tailscale
Serve answers there with a 400. Upstream (938fbfa6d, newer than the pin) leaves
them out also when Serve holds the port and answers as something else; talia is
not told of that and goes on offering them. Upstream asks Tailscale for its
addresses; talia goes by the interface, and by the numbers 100.64.0.0/10 only
when no interface is known as Tailscale's.
The addresses of the port at home (`HomeDoor`) are told only to the devices that get in there, each with `accountOnly: true`,
talia's own: an app makes no pairing link with such an address, pairs with it neither, and names it to no other server.
`HomeNetwork::endpoints` is `None` when the machine did not answer in time, so that the port stays where it is.

## For other features

- Fill in `ServerConfig` fields (`settings`, `auth`, `providers`, `keybindings`,
  `issues`, capability flags, …) with a `ConfigPart`; without one the field
  holds a valid empty value or upstream's default settings.
- Send `keybindingsUpdated`, `providerStatuses` and `settingsUpdated` from
  `ConfigPart::events`; they are kept in the config, and a settings change that
  renames the server sends a new snapshot instead.
- `WelcomeTargets` adds the bootstrapped project and thread to `welcome`.

## Missing

- `snapshotUnchanged` and `modelCapabilityProfiles`: a full snapshot is always
  valid. A part compacts its own fields through `ConfigPart::compactor` (the
  sparse settings and the overrides-only keybindings, by `talia-settings`).
- Environment themes, usage limits and host pressure events.
- `lastEventLoopStall`, and the `legacyThreadMigration` lifecycle event.

## Surprises

- A fresh upstream server's settings are not the decoded `{}`: loading adds
  `idleCompaction` and `providerDisplayNamesMigrated`.
- Upstream advertises 2 GiB attachments to a client that reaches it directly.

## Proof

`tests/upstream/discovery.sh` runs upstream's two modules on the made-up
machines of `discovery/cases.json`; `talia-app/tests/upstream/routes.sh` does
the same for `isDirectRouteRequest`.
`tests/upstream/record.sh` records the streams of upstream's server; the tests
compare key by key (`tests/it/allowed.rs` lists what may differ).
