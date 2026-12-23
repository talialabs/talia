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
  or the check of an installed agent older than fifteen (one that did not answer
  is left alone for a minute), kept in
  `<base>/caches/acp-registry/registry.json` for a day without network. Who has
  an index to hand does not wait for the next one.
  `fetch.rs`: HTTPS only, redirects followed; plain HTTP from this computer alone.
  `rpc.rs`: `server.searchAcpRegistry`, `server.prepareAcpRegistryAgent`,
  `server.uninstallAcpRegistryManagedBinary` (refused while the settings name the
  agent).
  `sessions.rs`: the sessions an agent keeps of its own:
  `server.listAcpRegistrySessions`, `importAcpRegistrySession` and
  `deleteAcpRegistrySession`. Each starts the agent, greets it, asks one thing
  and ends it: no session, no sign-in. An answer of more than 256 sessions is
  carried in pages of talia's own for 10 minutes. An import makes a thread in
  the project's folder that is bound to the session and then asks
  `talia_kernel::NativeHistory` for its history; a thread left without one is
  repaired by the next import. A session with a thread cannot be deleted.
  `sessions/providers.rs`: the model providers an agent lets a person set:
  `server.listAcpRegistryProviders`, `setAcpRegistryProvider` and
  `disableAcpRegistryProvider`. A change closes the instance's sessions and
  forgets its test session. Headers go to the agent and are never answered.
  `refusal.rs`: the error on the wire.
- `agents.rs`: what an instance of a registry agent has, installing it and
  starting it (a command of the user's own takes the package's program's place).
  `antigravity-acp` gets a `TMPDIR` of its own below
  `<base>/caches/acp-registry/run` at every launch, removed with its process
  (`spawner.rs`).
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
- `url_auth.rs`: a page an agent asks a person to open (`elicitation/create` in
  the mode `url`), from a test session, a thread or a management call. One stands
  per instance, as `auth.action` of its entry, for ten minutes, until
  `server.acceptAcpRegistryUrlAuth`; the agent is then told "accept". The entry
  is published at once (`ProviderSnapshots::restate`), also while it is checked.
  A sign-in asks for its own page in its own dialog.
- `feature.rs`: the driver. A turn with another model is refused by a session that
  cannot switch, as upstream does, where `talia-acp` would start anew. A model the
  agent refuses fails the turn with upstream's words.

## Devin's commands are run for it

Devin has no way to ask over ACP before it runs a command itself, so talia runs them for
it, behind the thread's approval (`talia-acp`'s notes have the rules). Only Devin is told of
this.

- Upstream knows Devin by its registry id alone. Here also a local command that names it
  (program, link, or an argument of a runner or shell).
- **Still only with full access**: a Devin known only by its greeting (the capability was
  told before that) and one that speaks version 2 of the protocol. It is ended after its
  greeting, before it has a session, with a sentence that says why. A wrapper that names
  Devin nowhere and greets as another agent is not known and runs its commands unasked.
- `plan_bypass`, an answer to a plan that ends the asking, is never offered, from any agent
  of the registry.
- Text generation offers Devin a terminal and refuses every command; upstream offers none,
  so there its commands run unasked. The test session and the session list send no prompt.
- A file Devin edits itself is asked about only if Devin asks, as upstream.
- Checked against upstream by the scenario `84-devin-commands` with `parity/fake-devin`; no
  real Devin was started.

## What else is Devin's own

`devin.rs`, for the same agents that are known as Devin above. Devin is asked for it with
`_meta` in the capabilities.

- **Subagents** (`cognition.ai/subagent_started`, `_completed`): each has its thread. Their
  updates come on the thread's own session and are sorted by `parentAgentId`.
- **Messages** are kept whole by Devin's own id for them, also when a subagent's words come
  between.
- **Tool calls** without a title get the name of the tool.
- **Skills**: `$name` of a skill Devin has told of becomes `/name`, in a message that begins
  a turn; one that steers is sent as it was written (as upstream).
- Checked by the scenario `85-devin-subagents` and against the functions of
  `devinAcp.ts` (`tests/oracle/devin.mjs`).

## Signing in

`talia-sign-ins` (`acp.rs`) runs `provider.auth.*` and `server.logoutAcpRegistry`
for these instances. `accounts.rs` lends it the agent and keeps, as upstream
does, that a person signed in here (`caches/acp-auth-*.json`, for the settings
that held then): no agent says so itself. A sign-out unsays it for all instances
of one agent.

## What differs from upstream

- Ways to sign in that need a terminal are not offered: there is no sign-in
  terminal (upstream leaves them out too where it has no PTY).
- `TALIA_ACP_REGISTRY_URL` stands in for the registry's address, so that a test
  can run one. The walk and parity point it at a closed port by default: talia
  does not read the proxy variables that keep upstream's test servers offline.

## What is missing

- Old npm versions are not pruned (upstream prunes when no other server shares
  the folder).
- The temporary folders of launches are not swept at the server's start, so a
  server that was killed leaves them.
- An agent and what it started end with a server that crashes or is killed (the
  group's watchdog of `talia-claude-cli`), but not a process the agent moved into
  a session of its own: upstream's systemd scope stops those at the next start.
- Sign-in in a terminal.
- Reading the options of every model, not only of the current one.
- What upstream does for single agents (Droid, OMP, OpenCode, Kimi,
  Claude's subagents). Of Copilot only its subagents (`copilot.rs`) and the way
  its tool calls are named are read; see `talia-acp`'s notes for the rest.
- Everything `talia-acp` lacks (see its notes), above all work after the end of a
  turn.

## What surprised us

- Upstream's replay agent is not the registry's `acp-replay-agent.ts` but
  `dev-replay-agent.ts`: its scenarios are "models", listed beside the options
  (`models`, `session/set_model`), not in `configOptions`.
- Upstream shows three snapshots before an instance is ready, and the probe waits
  5 s for commands that may never come, so "ready" takes at least that long.
- A stack array in an `async fn` is part of the future, and so of every caller's
  future. Two 8 KiB read buffers made the chain of an install need 1.4 MB of
  stack in a debug build, and a server aborted on it. They are on the heap now.

## Checked by

Upstream's own browser scenarios of the session list and import
(`parity/scenarios-upstream/run … acp-session-list-keeps-empty-cursor` and its
neighbours). The walk step lists a session, imports it, and sets and disables a
model provider; nothing runs upstream's own provider calls beside talia's.

`tests/it`: what the crate makes of sessions, commands, ways to sign in and of a
whole entry, search answers and refusals of an index, against upstream's own functions
(`tests/oracle/regenerate.sh`), and
the test session against a scripted agent with a manual clock. `parity/run`
31-acp-replay-turn runs upstream's replay agent against both servers. The walk
step "agents of the ACP Registry" searches a registry on this computer, adds an
agent with a scripted `npm` and has it answer in a thread. `tests/it/install.rs`
installs with scripted `npm` and `uv`, one of them on a 512 KiB thread;
`tests/it/binaries.rs` installs and removes
archives made by the system's `tar` and served by a stand-in fetch. No binary
download from the real registry has been tried, and no `.zip`.
