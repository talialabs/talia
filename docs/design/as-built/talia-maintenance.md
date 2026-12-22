# talia-maintenance

Which newer release of a provider's CLI is out, and the settings' one-click
update (`server.updateProvider`), for Claude, Codex, OpenCode, fx, Pi and
Antigravity. Kiro (it updates itself) and agents of the ACP registry offer
neither, as upstream.

## What exists

- `install.rs`: how the instance's program was installed, from its path: the
  program's own installer, npm, pnpm, Bun, Yarn or Homebrew, with upstream's
  command for each. `tests/upstream/make-installs.mjs` records upstream's
  answers for made-up installations.
- Antigravity: an `agy` on PATH from Google's installer runs `agy update`, any
  other one is for its owner. A `binaryPath` in the settings gets no note, as
  upstream.
- The server's own downloads (Antigravity, and the Codex of an account whose
  login the server keeps) are replaced by `talia-install` (`AgentDownloads`,
  asked by driver): the release lands beside the old one, so nothing waits and
  no session is held. Codex's releases are compared as versions, and with update
  checks off nothing is said of them; Antigravity takes any other release as
  newer. The person's own `codex`, run for such an account, is offered nothing.
- Pi: as the others, and `pi update --self` where no package holds it. Pi's
  binary release refuses that, unless Pi was told its own update command.
- `latest.rs`: the newest release, asked of whoever installed it (`npm`,
  `pnpm`, `bun`, `brew`, Claude's, fx's or Antigravity's release channel),
  kept for an hour. So is how it was installed, which an update finds out
  afresh.
- `run.rs`: one update at a time for an installation, not while one of its
  agents works, with upstream's messages in the snapshot's `updateState`. The
  installer goes on when the client leaves. From the check for running work to
  the end no session of the installation's instances opens, and their idle
  agents are ended first (`talia-sessions/src/holds.rs`).
- `machine_lock.rs`: upstream's lock under `$TMPDIR/t3code-provider-updates`,
  so that talia and T3 Code never replace one installation at once.
- An OpenCode 2 release is neither offered nor installed: talia cannot run it,
  and it converts the shared database for good.
- `talia-providers` asks for the advisory after each check, without holding the
  check up, and serves the call. `talia-sessions` says whether an instance is at
  work (`Sessions::at_work`).
- Update checks switched off in the settings: nothing is asked.

## What is missing

- Only an installation talia knows how to update is asked for a newer release,
  except fx's, Antigravity's and Pi's: upstream also says of the other
  providers' that a newer one is out.
- mise, Vite+, Volta, MacPorts and Windows installations are not recognised
  (MacPorts is for fx and Pi, mise for fx). A mise data folder of another name
  with `MISE_DATA_DIR` unset is not seen: upstream asks `mise which` and
  `mise ls`, talia takes what lies there for npm's and would update it.
- Installing a chosen version (`targetVersion`): talia has no list of
  compatible versions. `canInstallVersion` is false.
- Muse Code: no note and no update (`feat/provider-update-muse` holds a start
  that was never tested).
- The notes and updates of fx and Pi have no walk step (their lists of releases
  are on the network), and neither was tried with the real program, brew or
  port. Agents of the ACP registry get nothing, as upstream.
- A release that upstream's model manifest has withdrawn is still offered for
  fx, Pi and Antigravity.
- Automatic updates (`autoUpdateProviders`).
- Another server's agents on the same CLI are not seen; only its updates are,
  through the lock.
- With Homebrew the refresh (`brew update --auto-update`) runs as the release is
  asked for, at most once a minute, not only on upstream's provider refresh.
  `brew upgrade` is run with `HOMEBREW_NO_AUTO_UPDATE=1`, which upstream does not
  set: without it another release than the checked one could be installed.

## What surprised us

- `codex update` follows OpenAI's release channel, which lags npm: asking npm
  offers the same update again and again.
- A probe that times out must take its process group with it: a package
  manager's children keep its output open.
- npm refuses to run a package's install scripts unless named, so upstream's
  command has `--allow-scripts`; pnpm learned `--allow-build` in 10.4 and needs
  an exact version to take a young release.
