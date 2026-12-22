# talia-host

`HostFeature` answers what the app asks about the machine the server runs on.
The environment and home are handed in (`Machine`), so tests use a temporary one.

## What exists

- `tools.agentMcpServers`: the servers in the config files of Claude (each enabled
  instance, `homePath` or `CLAUDE_CONFIG_DIR` moving it), Codex, Grok Build, Kiro,
  Antigravity and fx, as upstream's `AgentMcpServers.ts` lists them. Read only, and
  no agent is run.

## Missing

- Icons of servers with an address: upstream fetches them from the network.
- A broken JSON file names no server; upstream's parser takes what it can read of one.
- Adding a found server copies it into the settings, as in upstream, but nothing in
  talia hands the settings' `mcpServers` to an agent yet.

## Proof

`tests/upstream/record.sh` lays `inputs.json` out below a temporary home, asks
upstream's server and keeps the answer; `cargo test` asks talia the same and
compares it as text.
