# talia-maintenance

Which newer release of a provider's CLI is out, the settings' one-click update
(`server.updateProvider`) and the updates that run by themselves
(`autoUpdateProviders`, off by default), for Claude, Codex and OpenCode.

## What exists

- `install.rs`: how the instance's program was installed, from its path: the
  program's own installer, npm, pnpm, Bun, Yarn or Homebrew, with upstream's
  command for each. `tests/upstream/make-installs.mjs` records upstream's
  answers for made-up installations.
- `latest.rs`: the newest release, asked of whoever installed it (`npm`,
  `pnpm`, `bun`, `brew`, Claude's release channel), kept for an hour.
- `run.rs`: one update at a time for an installation, not while one of its
  agents works, with upstream's messages in the snapshot's `updateState`. The
  installer goes on when the client leaves. From the check for running work to
  the end no session of the installation's instances opens, and their idle
  agents are ended first (`talia-sessions/src/holds.rs`).
- `machine_lock.rs`: upstream's lock under `$TMPDIR/t3code-provider-updates`,
  so that talia and T3 Code never replace one installation at once, and its work
  lease, which says that a server's agents work. talia holds one while a run or
  an awaited background task is open and a minute after, whatever its settings.
- `auto.rs` (`ProviderAutoUpdate.ts`): five minutes after the start and then
  every half hour. A release is installed once it has been the newest for a day,
  only while nothing works here or in another server's lease, and asked again
  right before the installer runs; if it may not, the instances show what they
  showed before. A failed one is retried once, a day later. What was seen is in
  memory: a restart starts the day again. `tests/upstream/make-auto.mjs` records
  what upstream's sweep asks for.
- An OpenCode 2 release is neither offered nor installed: talia cannot run it,
  and it converts the shared database for good.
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
- An update asked from the settings does not look at other servers' leases, as
  upstream's does not.
- `brew update` is not run before asking Homebrew for its newest release.

## What surprised us

- `codex update` follows OpenAI's release channel, which lags npm: asking npm
  offers the same update again and again.
- A probe that times out must take its process group with it: a package
  manager's children keep its output open.
- npm refuses to run a package's install scripts unless named, so upstream's
  command has `--allow-scripts`; pnpm learned `--allow-build` in 10.4 and needs
  an exact version to take a young release.
