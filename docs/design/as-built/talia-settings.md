# talia-settings

Upstream: `serverSettings.ts`, `shared/serverSettings.ts` (the patch), `shared/backgroundActivitySettings.ts`, `keybindings.ts`, `shared/keybindings.ts` `settingsSecrets.ts` and `mcpServerSecrets.ts`, pin `e6cb4d2`.

## What exists

- `Settings` (feature): loads `settings.json` in `Phase::Configure`, provides `SettingsReader` (with `changes()`) and `ProjectSettings`, registers `server.getSettings` and `server.updateSettings`, fills `ConfigParts`.
- Loading is upstream's whole load, with the write-back of older formats. A rejected file gives upstream's safe defaults and refuses every write.
- Updates: the patch, provider instance mutations, project changes, echoed redacted values, secrets that follow their address, secret files with rollback, atomic replacement.
- At start, in the background, the entries of projects that are gone are removed (`ProjectSettingsOverrideSweep.ts`); a deleted project keeps its worktree cleanup.
- Edits of `settings.json` and `keybindings.json` made beside the server: the folders of the files are watched, also those that links lead to (`watch.rs`), and a file is read once it has not changed for 100 ms, as upstream does. The database's writes in the same folder do not wake it on Linux. A look every two seconds finds what no event tells: a folder that was replaced, a link in the middle of a chain, a file held open while it is written.
- `SecretFiles`: `<state>/secrets/<name>.bin`.
- The sensitive values of MCP servers (variables, headers, OAuth client secrets), the machine's and a project's: kept in the store, redacted in the file and for clients, moved along with a rename (`storedAs`), and filled in for `SettingsReader`, which is how a session's CLI gets them.
- The client's redacted form and `settingsUpdated` events.
- The compact forms, for a client whose digest of the defaults is upstream's: `sparseSettings` and `settingsPatched` in the config stream, `SparseServerSettings` as the answer of an update, and only the keybindings that differ from the defaults. `talia-config` runs them through `ConfigPart::compactor`.
- `keybindings.json`: written with the defaults on a first start, given the defaults it lacks on later ones (`keybindings-migrations` records the late ones), read with comments and trailing commas, served as `keybindings` and `issues` of the config item with `keybindingsUpdated` events, and changed by `server.upsertKeybinding` and `server.removeKeybinding`, whose answers hold only what differs from the defaults when the client asks and its digest of them matches. A failure at start is only logged. While the file cannot be read, `server.getConfig` and `subscribeServerConfig` fail with `KeybindingsConfigParseError` (`ConfigPart::refusal`).
- `SettingsWriter::take_in` (`take_in.rs`): the settings and keybindings of an imported home beside one's own. An object is merged entry by entry; what is set here stays. It answers with the paths of what came, of what stayed and of what is the same on both, for each setting of a project by itself. Two entries that differ only in their secrets are the same. Keybindings that cannot be read or written do not undo the settings; the answer says why (`keybindings_failed`). Projects are named by their ids here. What an earlier import brought (`before`) and is gone does not come again. "Set here" is what differs from a server that nobody has changed (`untouched`), which is more than the defaults: a load adds `idleCompaction`. What only repeats other settings (`compactIdleThreads`, the three records of projects for older clients) is made anew after the merge, and nobody is told of it.
- `take_keys.rs`: with `keys` in `take_in`, the plain API keys at the places named there come too, read from that home's own secret files (`talia-import.md`). An error of that save is told without its cause, which may quote a value.
- `SettingsWriter::hold_pulls`: where "Automatically pull" is on for all, it is switched off for the projects that an import is about to bring. It also marks the settings of projects as moved (`projectSettingsFolded`): the rows that come may be older than the settings that come after them, and the next load would read those first. Where the other `settings.json` cannot be read, or the import is cut off before the settings, what only the rows have is not shown here; the next import brings it.

## What is missing

- Upstream drops SSH `deviceHosts` that lead to this machine (`ssh -G`) when they are saved; talia stores the patch as sent.
- Left out on purpose: managed policy.

## Proof

`tests/upstream/record.sh` runs upstream's service on the folders and changes of `cases.mjs`; `cargo test` compares, after the load and after each change, the settings, both clients' forms, the sparse answer, `settings.json`, the secret files and the error byte for byte, and the sparse snapshot and patches of the config stream with upstream's own functions'. The project changes go through upstream's service method, with the few lines of `ProjectService.ts` that call it copied into `record.mjs`.

The keybinding cases (`keybinding-cases.mjs`) run upstream's service the same way, and compare the files after the start and after each change, the config state, each answer and each event. The files and lists repeat, so the recording holds each rule and each piece of a file once.

## What surprised us

- A file upstream refuses loads as defaults on both sides, so a wrong test file passes and proves nothing. A case now says `rejected` when it means to be, and the recorder fails otherwise.
- `talia-schema` holds the wire codec of `ServerSettings`, so two decode errors say `| null` where upstream says `| undefined`. The test names the two cases.
- Upstream never rewrites an MCP value written into the file.
- Upstream announces each change of the settings twice: once after the write, and again when its watcher sees the file. So does talia. A change of the keybindings is announced once.
- An entry upstream cannot read stays in the file through every change, and a shortcut that does not parse is still saved; it then shows as an issue.
- A default added late is matched against the rule the user saved, so `when: "false"` on the new keys is how one is refused.
- Tasks do not start in the order they were spawned. A change of the settings takes its place in the queue before its task is spawned (`SettingsService::change`); without that, of two changes that arrived together the older one was sometimes written last. The app sends two when a variable is typed: its name with an empty value, then the secret.
