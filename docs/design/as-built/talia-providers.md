# talia-providers (T18)

The configured provider instances: the `AdapterCatalog` built from the driver list, the `providers` part of the server config, its `providerStatuses` events and `server.refreshProviders`. `ProvidersFeature` needs `Env` and `ServerOptions`, takes `SettingsReader` if there is one and the default settings if not.

## What exists

- **Instances** as upstream derives them: those in the settings, a built-in one for each driver they do not name, and those a project turns on. Ordered as upstream orders them.
- **Claude**: `claude --version` and a session asked `initialize` and `get_settings`, then closed. Version, sign-in state and its wording, subscription label, custom endpoint, models (bundled ones the version can run, ones the CLI reports, custom ones, effort caps, "new" badge), slash commands, upgrade message, compatibility rating. Missing, too old, signed out, failing and hanging CLIs.
- **Other drivers** are listed as upstream lists them while off. One the settings have on (Codex by default) is listed on, with status `error` and "not available on this server yet": the web app decides from the settings what is on and starts a new thread with the first such agent that has no error. Grok Build (`cursor`, upstream's `@cursor/sdk` in a Node worker) is left out on purpose for now: an account of it that is on says "Grok Build does not run in talia yet." and counts as installed, or the settings page would read "Not found". Unknown drivers and unreadable Claude configs are "unavailable".
- **One hook per driver** (`talia_kernel::ProviderStatus`, from `DriverFactory::status`): the pending snapshot, the check with the limits, the limits alone, what a turn's report means and what a folder offers. An adapter crate returns one beside its adapter. Claude's is here (`claude::Status`); a driver without one is listed as below.
- **Continuation key**: `AdapterCatalog::metadata` gives each Claude instance `claude:home:<real path>`, upstream's `continuationKey`. Instances with the same key share their native conversations.
- **Usage limits** (`usage.rs`, upstream's `applyUsageLimitsUpdate`): a signed-in Claude is asked `get_usage` with its check (4 s), a turn's `rate_limit_event` moves a window (`RateLimitReports`), `server.refreshProviders {limitsOnly}` reads them again, and a client that asks gets `/usage-limits`. Another account in the same instance starts empty.
- **Refresh**: all at once, requests made during a check share it; a failed check after a ready one keeps the models. Checks run at start and when settings change.
- **A settings change** builds the instances it touches again, and each starts from the entry before it, merged as `mergeProviderSnapshot` merges (`Registry::succeeding`): the models stay listed until the new check ends, and after a check that failed. Which stay is the driver's rule, the new driver's when the driver changed. A disabled instance keeps them; custom models that were removed go; an entry that cannot be read or has no driver starts empty. Folders are read anew. A change of name, colour or usage access alone is none of this: the instance keeps what was found about it, its entry stays as it was but for those, and after another usage access it is checked at once (`Registry::relabelled`, upstream's `runtimeEqual`). `tests/oracle/settings-change.mjs` records upstream's server over such changes.
- **The periodic check** (`registry/periodic.rs`, upstream's `makeManagedServerProvider`): each instance has a timer of its own, by `providerHealthRefreshInterval` as upstream resolves it from the profiles, and runs when the background policy asks for work on that instance (`talia_kernel::BackgroundWork`; without a policy, while a client watches the list). A driver says whether it wants the whole check (`ProviderStatus::checks_on_interval`: Codex only one that is not ready or whose limits could not be read and is not signed out; OpenCode only a list that failed or still loads; every other driver each time) and whether its limits are read alone instead (`rereads_limits`: OpenCode Go's windows, or a failed reading, of a ready signed-in account). A failure over a ready entry is not shown: the next look comes after 30 s and shows what it finds. What a driver records of a discarded failure it does not (`check_deferring`: Codex's and Kiro's model lists).
- **Folders**: `server.refreshProviders` with an `instanceId` and a `cwd` asks the instance what it offers in that folder (skills from `talia_claude`, slash commands from the CLI run there) and puts it into that instance's `workspaceSnapshots`. The composer's `$` list needs it. Up to 16 folders an instance, good for five minutes; simultaneous requests share one scan. A client that asks on demand gets only the folder it named, and its config stream carries none. A thread's worktree that is gone is scanned as its project's folder, kept under the worktree's path with `fallbackCwd` until the folder is back (`WorktreeRestore::scan_directory`). After a setup script every instance that has read the folder, or is reading it, reads it again; if its skills, models or commands differ then, `workspaceRescannedAt` says so. A Claude session that starts has its own instance do the same for its folder (`rescan_instance_workspace`, upstream's `workspaceRescans`).
- A client that asks on demand, may operate and does not ask for a fresh scan also has the folder's next checkpoint made ready (`CheckpointScopes`), without waiting for it.
- **After a reset** (`registry/overdue.rs`, not in upstream): a failed reading of limits keeps the last good one, as upstream, so an account could stay at its old number until the next periodic check that succeeds. A window that still names a reset in the past, however new its reading, is read again on a ladder, per instance: 18 readings in the first hour at most, 12 in each later one. Only while the background policy lets that instance work and the periodic checks are on, and not without a network route; another network makes the next one due, 15 s after the last at the soonest. The ladder begins anew only for a reset that passed after the last reading and 10 min after the one before, so no time a provider names makes it loop. Announced as `limitsReadAfterReset`; nothing else on the wire differs.
- **Kept status** (`cache.rs`, `providerStatusCache.ts`): after a check or a reading of the limits an instance's entry is written to `<base_dir>/caches/<instance>.json`, and the server's next start shows it until the first check ends. An instance that names secrets is not kept, as what its agent says may repeat one; upstream writes its file too, and shows nothing from it at a start.
- **MCP servers that failed to start**: `mcpStartupFailures` of an instance, from `talia_provider::McpSessions`, for clients with `providers:manage`. A change is sent as `providerStatuses`.

## Proof

`tests/oracle/regenerate.sh` starts upstream's real server with a private home and about thirty scripted `claude` instances (`tests/fixtures/scenarios.json`) and records `providers`. `tests/it/upstream.rs` builds the same folder and compares every field and the order, apart from `checkedAt`; `usageLimits` is compared for Claude only. `tests/oracle/status-cache.mjs` records what upstream shows of a kept entry after a restart (`tests/it/cache.rs`). `tests/oracle/usage-limits.mjs` records what upstream's functions make of invented answers (`tests/it/usage.rs`). It also records two folders asked on demand. The same script writes `data/disabled.json` and `data/claude-policy.json`. `tests/oracle/interval.mjs` runs upstream's `makeManagedServerProvider` under Effect's test clock over made-up answers and times and records what it asks for and shows, both drivers' rules on every entry, and the interval of the settings; `tests/it/interval.rs` replays it with a `ManualClock`, and Codex's and OpenCode's crates hold their rules against its table.

An instance's environment and Claude home are `talia_claude::settings::Instance`, so a probe runs as the sessions do.

## What is missing

- Usage: reset credits and usage access (they need the account's token), the usage page and its history, hub sources.
- Every driver but Claude, installation and the look-up of the newest CLI version. Until
  installation and the other sign-ins are built a snapshot says it can do neither, Claude's that it can sign in (`talia-sign-ins`; Cursor's has no `setup` at all: with one the app
  says an API key is set), so the app offers no button that would fail.
- Of the folder catalogs: the config stream has no digests, and a catalog that is still pending is only tried again when a client asks.
- Grok Build's own quick retry (`retryCheckSoon`) comes with Grok Build.
- A probe does not wait for gateway model discovery after `initialize`, so a gateway's models may appear only at the next check.
- `Adapters` passes a factory the whole settings entry as JSON. `talia_claude::ClaudeFeature` puts `ClaudeFactory` into `DriverList` and `talia-server` loads it; no test here runs that factory.

## The models

Claude's list, the versions that run them and the capping of efforts come from
`Host.models` (`talia_claude::ClaudeModels`, `talia-claude.md`). A check starts a
download when one is due and goes on with what is at hand; what the CLI listed
is kept there for the ids a cloud backend's turns are sent.
`server.refreshProviders` with `modelCatalogOnly` downloads a manifest that is
five minutes old and checks everything again when it is another one;
`refreshModels` downloads at once, and asks each instance that learns its models
in a session of its own (Antigravity) for them again (`ProviderStatus::refresh_models`).
A download that a check started publishes the list
again, as upstream's `refreshCompatibility`.

Every `compatibilityAdvisory` is written here (`applyProviderCompatibility`);
the drivers write none. A session of an instance rated broken is not opened
(`BrokenRuntimes`, asked by `talia-sessions`): the instance is checked again
first.

Open of the model manifest:

- Upstream rates Codex at its handshake; here the last check does.
- The versions that `talia-pi` and `talia-opencode` refuse themselves are the
  bundled manifest's and do not follow a download.
- `talia-install` asks the bundled manifest whether it may keep or install a
  Codex (`talia_codex::managed::is_supported_version`), so a download that
  withdraws one is not heeded there.
- The warnings and the "new" badge were not seen in a browser.

## What surprised us

- A `claude --version` that exits with a failure gives no version, even if it printed one.
- A missing CLI still lists every model: the models of the "not checked" snapshot survive the failed check.

## Changes outside the crate

- `talia-kernel`: `ProviderSnapshots::rescan_instance_workspace`, called by `talia-claude` when a session starts.
- Usage limits: `talia-kernel` `RateLimitReports`; `talia-claude` hands `rate_limit_event` to it.
- `talia-claude`: `catalog::listed()`; its generated catalog also holds `shortName`, `isDefault`, `isLegacy`, `releasedAt` and the version bounds.
- `talia-claude-cli`: `executable::version_in`, `--version` run in a directory.
- The hooks: `talia-kernel` `ProviderStatus`, `TextGenerator`, `DriverFactory::{status, text_generator}`. `talia-launch` asks any driver that has a `TextGenerator` for titles, branch names and commit messages, not only Claude.
- `talia-kernel`: `WorktreeRestore::scan_directory` (the folder itself by default), built in `talia-vcs`.
- `talia-kernel`: `SettingsReader::changes()`, silent by default. `talia-settings` should implement it, or settings changes are only seen at the next check.
