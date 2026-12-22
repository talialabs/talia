# talia-install

Installing, updating and removing the agents' programs from the settings page:
`provider.install.start`, `.subscribe`, `.cancel`, `.remove`. Upstream:
`providerInstallation.ts`, `AntigravityInstallation.ts`, `antigravityCliRelease.ts`.

## What exists

Claude Code and Codex are installed by their vendors' scripts, run as upstream
runs them, with `~/.local/bin` on the `PATH` of every instance. Antigravity is
installed by Google's script, and by the server's own download when the script
leaves no `agy` that serves. Only the server's own download can be removed.

The server's own Antigravity runtime, in
`<base>/tools/antigravity-acp/<platform>-<arch>/`, laid out as upstream's, so that
`versions/` and `active.json` of an imported home are read as they are.

The code that fetches, runs and removes is kept in few files:

- `download.rs`: all that comes from the network. HTTPS only, except from this
  machine; up to ten redirects are followed, each held to the same rule. Sizes
  are bounded as upstream bounds them, and a connection that brings nothing for
  five minutes has broken off.
- `run.rs`: all that is run: `tar`, to look into the archive and take the one
  program out of it, and the program itself, asked over ACP who it is.
- `tree.rs`: all that is removed, moved or made read-only, and the lock folder
  that two servers on one home share. A lock that another server took for stale
  is noticed before each step and left alone.
- `antigravity.rs`: the order of the steps. `release.rs`: which release there is.
  `state.rs`: what the settings page is told. `service.rs`: the four calls.
- `vendor.rs`: the vendors' scripts. The script is fetched by `curl` and run by
  `/bin/sh` in a process group of its own, which is ended on cancel, after 15
  minutes and as the server stops.

`talia-antigravity` reads the runtime (`managed.rs`), uses it where no `agy` on
`PATH` serves (`on_path.rs` asks each, as upstream), leases a release from the
moment it is chosen until its process ends, and says `canInstall`. Old releases go
when a new one is activated and as the server starts.

A release is accepted on its SHA-512, its size, the listing of its archive and
what the program says of itself, as upstream. Upstream checks no signature, and
neither does this.

`TALIA_ANTIGRAVITY_RELEASES=http://127.0.0.1:<port>/` asks a release server on
this machine in place of Google's, for tests. Any address that is not of this
machine is ignored.

## What is missing

- **Codex with `setupMode: managed`** (upstream's private download) cannot be
  installed, and upstream's installation gate is not built.
  `server.updateProvider` replaces Antigravity's download through
  `AgentDownloads`; for managed Codex it is not built.
- Upstream does not offer a release that its model manifest has withdrawn.
- Upstream looks for a newer release as the driver starts and when the settings
  change. Here it is looked for when somebody watches the installation.
- macOS: the download has not been tried against Google, nor anywhere against
  Google's real server.

## Proof

`tests/upstream/record.sh` asks upstream's server what it says of each instance
before anything is installed. `tests/it` installs from a release server on the
test's own machine, and runs the scripts through a `curl` of its own. The walk
steps "Antigravity installed from its settings" and "Claude Code installed by
its own script" do the same in the web app. No vendor's real script is run by a
test.
