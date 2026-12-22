# talia-settings

Upstream: `serverSettings.ts`, `shared/serverSettings.ts` (the patch), `shared/backgroundActivitySettings.ts` and the MCP-free parts of `settingsSecrets.ts`, pin `e6cb4d2`.

## What exists

- `Settings` (feature): loads `settings.json` in `Phase::Configure`, provides `SettingsReader` (with `changes()`) and `ProjectSettings`, registers `server.getSettings` and `server.updateSettings`, fills `ConfigParts`.
- Loading is upstream's whole load, with the write-back of older formats. A rejected file gives upstream's safe defaults and refuses every write.
- Updates: the patch, provider instance mutations, project changes, echoed redacted values, secrets that follow their address, secret files with rollback, atomic replacement.
- Edits of the file made beside the server: it is looked at every 100 ms and read once it stops changing.
- `SecretFiles`: `<state>/secrets/<name>.bin`.
- The client's redacted form and `settingsUpdated` events.
- A state folder without `keybindings.json` gets upstream's default one at start, and `keybindings-migrations`, both byte for byte; a failure is only logged (`record-keybindings.mjs`).

## What is missing

- Keybindings beyond those first files: an existing file is not read, backfilled or served.
- The sparse settings form (`sparseResult`, `sparseSettings`, `settingsPatched`): every client gets the full settings.
- The SSH probe of `deviceHosts` in `ws.ts`; the patch is stored as sent.
- Upstream's sweep, at start, of entries whose project is gone (`ProjectSettingsOverrideSweep.ts`).
- Left out on purpose: managed policy, secret providers, secrets of MCP servers. Writing a secret provider or a sensitive MCP value is refused. An MCP value stored by upstream is not filled back in, and a redacted one with nothing stored keeps `valueRedacted` where upstream drops it.

## Proof

`tests/upstream/record.sh` runs upstream's service on the folders and changes of `cases.mjs`; `cargo test` compares, after the load and after each change, the settings, both clients' forms, `settings.json`, the secret files and the error byte for byte. The project changes go through upstream's service method, with the few lines of `ProjectService.ts` that call it copied into `record.mjs`.

## What surprised us

- A file upstream refuses loads as defaults on both sides, so a wrong test file passes and proves nothing. A case now says `rejected` when it means to be, and the recorder fails otherwise.
- `talia-schema` holds the wire codec of `ServerSettings`, so two decode errors say `| null` where upstream says `| undefined`. The test names the two cases.
- Upstream never rewrites an MCP value written into the file.
- Upstream announces each change twice: once after the write, and again when its watcher sees the file. So does talia.
