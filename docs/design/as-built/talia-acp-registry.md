# talia-acp-registry

Agents a person added, over the Agent Client Protocol: upstream's `acpRegistry`
driver (`packages/provider-acp-registry`): agents of the public ACP Registry
(npm and PyPI packages, and binaries), and agents started by a command of their
own (`source: "local"`). The protocol and the sessions are
`talia-acp`'s; this crate is the `Flavor`, the `ProviderStatus` and the
`DriverFactory`.

## What exists

- `settings.rs`: an instance (`AcpRegistrySettings`) and the environment of its
  agent. `launch.rs`: whether the program is there, how it is started, what it is
  told of its client.
- `flavor.rs`: how a model is chosen (the model option, else `session/set_model`;
  a custom model is asked for although not listed; an unlisted one is refused),
  which mode choices a person may make, and that tools are offered on demand.
- `status.rs`: the entry in the provider list. A test session in the server's
  folder reads models, options, modes, commands, skills and abilities, is deleted
  if the agent can, and the process ends. It never signs in. A success stands for
  15 minutes, 30 s to 5 min if it listed at most one model.
- `live.rs`: what a running session says of its models, options and commands, laid
  over the entry in the provider list, as upstream's
  `applyAcpRegistryLiveConfiguration` does. A new test session clears it.
- `text.rs`: titles, branch names and commit messages written by an added agent,
  in a hidden session that may do nothing and never signs in.
- `index.rs`: the registry's index (entries that do not hold to upstream's schema
  are left out), the download this computer takes, and the search.
  `catalog.rs`: the index fetched when a search finds it older than five minutes,
  kept in `<base>/caches/acp-registry/registry.json` for a day without network.
  `fetch.rs`: HTTPS only, redirects followed; plain HTTP from this computer alone.
  `rpc.rs`: `server.searchAcpRegistry`, `server.prepareAcpRegistryAgent`,
  `server.uninstallAcpRegistryManagedBinary` (refused while the settings name the
  agent).
  `refusal.rs`: the error on the wire.
- `agents.rs`: what an instance of a registry agent has, installing it and
  starting it (a command of the user's own takes the package's program's place).
  One install, look or removal of an agent at a time, however long it takes
  (upstream's `withInstallPermit`); the lock file of a binary install is for
  other servers.
- **What runs, downloads and deletes** (for review): `command.rs` runs a program
  in a process group of its own, with limits; `packages.rs` runs
  `npm install --global` or `uv tool install` with their folders set below
  `<base>/tools/<id>/<version>` and writes a receipt below
  `<base>/caches/acp-registry/package-installs`; `binaries.rs` downloads an
  archive (1 GiB at most, its SHA-256 checked when the index gives one), lists it
  before `tar` or `unzip` unpacks it into `<base>/tools/<id>/<version>/<platform>`,
  takes only a program that is inside that folder once links are followed, and
  uninstalls by deleting those folders (never through a link). A package install
  is never deleted.
- `feature.rs`: the driver. A turn with another model is refused by a session that
  cannot switch, as upstream does, where `talia-acp` would start anew. A model the
  agent refuses fails the turn with upstream's words.

## What differs from upstream

- `setup.canAuthenticate` is always false: there is no sign-in terminal or button.
- `TALIA_ACP_REGISTRY_URL` stands in for the registry's address, so that a test
  can run one. The walk and parity point it at a closed port by default: talia
  does not read the proxy variables that keep upstream's test servers offline.

## What is missing

- Old npm versions are not pruned (upstream prunes when no other server shares
  the folder). A newer version in the registry is seen when the index is fetched
  again, not by the status check itself.
- Sessions made outside talia (list, import, delete), sign-out, sign-in through a
  web page, providers the agent lets a person set.
- The stdio bridge to the MCP server (`acp-mcp-bridge`): an agent that takes no
  MCP over HTTP gets no talia tools.
- Reading the options of every model, not only of the current one.
- What upstream does for single agents (Devin, Droid, OMP, OpenCode, Copilot,
  Kimi, Claude's subagents), and compaction by an advertised command.
- Everything `talia-acp` lacks (see its notes), above all work after the end of a
  turn and `terminal/*`.

## What surprised us

- Upstream's replay agent is not the registry's `acp-replay-agent.ts` but
  `dev-replay-agent.ts`: its scenarios are "models", listed beside the options
  (`models`, `session/set_model`), not in `configOptions`.
- Upstream shows three snapshots before an instance is ready, and the probe waits
  5 s for commands that may never come, so "ready" takes at least that long.

## Checked by

`tests/it`: what the crate makes of sessions, commands, ways to sign in and of a
whole entry, search answers and refusals of an index, against upstream's own functions
(`tests/oracle/regenerate.sh`), and
the test session against a scripted agent with a manual clock. `parity/run`
31-acp-replay-turn runs upstream's replay agent against both servers. The walk
step "agents of the ACP Registry" searches a registry on this computer, adds an
agent with a scripted `npm` and has it answer in a thread. `tests/it/install.rs`
installs with scripted `npm` and `uv`; `tests/it/binaries.rs` installs and removes
archives made by the system's `tar` and served by a stand-in fetch. No binary
download from the real registry has been tried, and no `.zip`.
