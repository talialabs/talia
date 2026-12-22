# talia-maintenance

Which newer release of a provider's CLI is out, and the settings' one-click
update (`server.updateProvider`), for Claude, Codex and OpenCode.

## What exists

- `install.rs`: how the instance's program was installed, from its path: the
  program's own installer, npm, pnpm, Bun, Yarn or Homebrew, with upstream's
  command for each. `tests/upstream/make-installs.mjs` records upstream's
  answers for made-up installations.
- `latest.rs`: the newest release, asked of whoever installed it (`npm`,
  `pnpm`, `bun`, `brew`, Claude's release channel), kept for an hour.
- `run.rs`: one update at a time for an installation, not while one of its
  agents works, with upstream's messages in the snapshot's `updateState`. The
  installer goes on when the client leaves.
- `talia-providers` asks for the advisory after each check, without holding the
  check up, and serves the call. `talia-sessions` says whether an instance is at
  work (`Sessions::at_work`).
- Update checks switched off in the settings: nothing is asked.

## What is missing

- Only an installation talia knows how to update is asked for a newer release.
  Upstream also says of the others that a newer one is out.
- mise, Vite+, Volta, MacPorts and Windows installations are not recognised.
- Installing a chosen version (`targetVersion`): talia has no list of
  compatible versions. `canInstallVersion` is false.
- Automatic updates (`autoUpdateProviders`).
- New sessions are not held back while an installer runs, and a second talia or
  T3 Code server's agents on the same CLI are not seen.
- `brew update` is not run before asking Homebrew for its newest release.

## What surprised us

- npm refuses to run a package's install scripts unless named, so upstream's
  command has `--allow-scripts`; pnpm learned `--allow-build` in 10.4 and needs
  an exact version to take a young release.
