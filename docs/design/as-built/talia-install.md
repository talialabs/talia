# talia-install

Installing, updating and removing the agents' programs from the settings page:
`provider.install.start`, `.subscribe`, `.cancel`, `.remove`. Upstream:
`providerInstallation.ts`, `AntigravityInstallation.ts`, `antigravityCliRelease.ts`,
`CodexInstallation.ts`.

## What exists

Claude Code and Codex are installed by their vendors' scripts, run as upstream
runs them, with `~/.local/bin` on the `PATH` of every instance. Antigravity is
installed by Google's script, and by the server's own download when the script
leaves no `agy` that serves. A Codex instance with `setupMode: managed` uses a
`codex` of the person's own that serves, and otherwise the server's own download.
Only what the server downloaded can be removed.

The one-click update of a provider's card (`server.updateProvider`) replaces the
server's own Antigravity and Codex through `AgentDownloads`, which `service.rs`
provides: it installs as the setup page does and tells each step.

The server's own Antigravity runtime, in
`<base>/tools/antigravity-acp/<platform>-<arch>/`, laid out as upstream's, so that
`versions/` and `active.json` of an imported home are read as they are.

The server's own Codex, in `<base>/tools/codex/`, likewise: `active.json` and a
folder a version. The release is the one upstream pins (size and SHA-256 are
in `codex/release.rs`); newer ones are looked for on npm and checked against
OpenAI's published SHA-256. A release older than the pin is updated as the server
starts. `talia-codex` asks for the program through `managed::Programs`; the
release it gets is not removed while that is held.

The code that fetches, runs and removes is kept in few files:

- `download.rs`: all that comes from the network. HTTPS only, except from this
  machine; up to ten redirects are followed, each held to the same rule. Sizes
  are bounded as upstream bounds them, and a connection that brings nothing for
  five minutes has broken off.
- `run.rs`: all that is run: `tar`, to look into the archive and take the one
  program out of it, and the program itself, asked over ACP who it is.
- `tree.rs`: all that is removed, moved or made read-only, and the lock folder
  that two servers on one home share. A lock that another server took for stale
  is noticed before each step and left alone. (Codex's staging folders are
  `Scratch` from here too.)
- `antigravity.rs` and `codex.rs`: the order of the steps. `release.rs` and
  `codex/release.rs`: which release there is. `codex/layout.rs`: what is read of
  an installation. `codex/local.rs`: the person's own `codex`, asked for its
  version. `state.rs`: what the settings page is told. `service.rs`: the four
  calls.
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
machine is ignored. `TALIA_CODEX_RELEASES` does the same for Codex, together
with `TALIA_CODEX_PIN=<version>:<sha256>:<bytes>`, the release that stands in for
the pinned one.

## Where Codex differs from upstream

- A download that breaks off is taken up where it stopped, not begun again. One
  of which nothing has arrived fails at once, as upstream's does.
- Install, cancel and remove wait until the disk has been read as the server
  starts (upstream has read it before it serves).
- What a crash left of a removal (`tools/.remove-codex-*`) goes at the next
  start.
- Nothing is pruned in a `tools/codex` that is itself a link.
- What was found of the person's own `codex` is not kept from one start of the
  server to the next.

## What is missing

- Upstream's installation gate is not built.
- The real Codex download has never been tried, and no real Codex has been
  installed by talia.
- Upstream does not offer a release that its model manifest has withdrawn.
- Upstream looks for a newer Codex with each check of a kept account. Here it is
  looked for when the list asks what an update would bring, which follows each
  check, and when somebody watches the installation; at most hourly, as upstream.
- macOS: the download has not been tried against Google, nor anywhere against
  Google's real server.

## Proof

`tests/upstream/record.sh` asks upstream's server what it says of each instance
before anything is installed, and runs upstream's `CodexInstallation.ts` on the
packages in `tests/fixtures/codex/` (`tests/it/codex.rs` compares each case:
phases, the state at the end, and every file left behind). `tests/it` installs from a release server on the
test's own machine, and runs the scripts through a `curl` of its own. The walk
steps "Antigravity installed from its settings" and "Claude Code installed by
its own script" do the same in the web app. No vendor's real script is run by a
test.
