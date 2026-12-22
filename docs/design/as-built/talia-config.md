# talia-config

`ConfigFeature` registers `subscribeServerConfig`, `server.getConfig`,
`server.probe` and `subscribeServerLifecycle`, and advertises `connectionProbe`.
It needs `ServerOptions`, `Env` and `Environment` (from `talia-web`).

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
- Editor, file manager, remote-open and direct endpoint discovery (empty lists).
- Environment themes, usage limits and host pressure events.
- `lastEventLoopStall`, and the `legacyThreadMigration` lifecycle event.

## Surprises

- A fresh upstream server's settings are not the decoded `{}`: loading adds
  `idleCompaction` and `providerDisplayNamesMigrated`.
- Upstream advertises 2 GiB attachments to a client that reaches it directly.

## Proof

`tests/upstream/record.sh` records the streams of upstream's server; the tests
compare key by key (`tests/it/allowed.rs` lists what may differ).
