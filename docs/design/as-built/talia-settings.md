# talia-settings

Upstream: `serverSettings.ts`, the MCP-free parts of `settingsSecrets.ts`, pin `e6cb4d2`.

## What exists

- `Settings` (feature): loads `settings.json` in `Phase::Configure`, provides `SettingsReader`, fills `ConfigParts`.
- `SettingsService::load`: upstream's whole load, including the write-back of the older formats (provider records, project overrides from the database, inline secrets into the secret store). Without a database it never writes.
- A rejected file gives upstream's safe defaults and keeps the failure for later writes to report.
- `SecretFiles`: `<state>/secrets/<name>.bin`.
- The client's redacted form (by the `clientCapabilities` query of the socket) and `settingsUpdated` events.

## What is missing

- `server.getSettings`, `server.updateSettings`, the `ProjectSettings` port and watching the file. Until then nothing is ever sent on the change channel.
- Keybindings.
- The sparse settings form (`sparseSettings`, `settingsPatched`): every client gets the full `settings`.
- Left out on purpose: managed policy, secret providers, secrets of MCP servers. So an MCP value stored by upstream is not filled back in, and a redacted one with nothing stored keeps `valueRedacted` where upstream drops it. Clients are shown MCP values redacted, as upstream does.

## Proof

`tests/upstream/record.sh` runs upstream's service on the folders of `cases.mjs`; `cargo test` compares the settings, both clients' forms, `settings.json`, the secret files and the failure byte for byte.

## What surprised us

- A file upstream refuses loads as defaults on both sides, so a wrong test file passes and proves nothing. A case now says `rejected` when it means to be, and the recorder fails otherwise.
- `talia-schema` holds the wire codec of `ServerSettings`, so two decode errors say `| null` where upstream says `| undefined`. The test names the two cases.
- Upstream rewrites legacy shapes on read but never an MCP value written into the file.
