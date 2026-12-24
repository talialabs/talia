# talia-maintenance

Which newer release of a provider's CLI is out, the settings' one-click update
(`server.updateProvider`) and the updates that run by themselves
(`autoUpdateProviders`, off by default), for Claude, Codex, OpenCode, fx, Pi,
Antigravity and Muse. Kiro (it updates itself) and agents of the ACP registry offer
neither, as upstream.

## What exists

- `install.rs`: how the instance's program was installed, from its path: the
  program's own installer, npm, pnpm, Bun, Yarn or Homebrew, with upstream's
  command for each. `tests/upstream/make-installs.mjs` records upstream's
  answers for made-up installations.
- `managers.rs`: what mise, Volta and Vite+ installed. `mise upgrade <tool>` only
  where `mise which` names the program that runs, the install is active at
  `latest` and it is started through a shim or the `latest` link (the newest
  release is then `mise latest`); `volta install` only where Volta holds the
  package and the command is its shim or its script; `vp i -g` for a command in
  Vite+'s folder, its newest release from the npm beside Vite+'s own Node. A
  mise install that no upgrade would move is told who updates it. Vite+'s shim
  set to `system_first` and Omarchy's account dispatcher are looked past.
  `tests/upstream/make-managers.mjs` records upstream's answers, with scripted
  managers. mise, Volta and Vite+ are asked and run in the folder the version
  was read in, as upstream runs them in its server's folder (the state folder
  for Claude): a project's mise pin or dependency there is what answered.
  Everything else is run from the home folder. Stricter than upstream: `mise
  upgrade` and `volta install` are offered only where the release mise or Volta
  holds is the one that was read, and a Pi that leads into Volta without that
  proof (a link to its shim) is offered nothing, where upstream offers `pi update
  --self`, which writes with npm into Volta's folder. Volta's release is read
  from its image's `package.json`; where that is elsewhere there is no button.
- As upstream, and left so: "Provider updated." is said when `mise latest` fails
  and nothing can be compared; an instance set to mise's version folder by hand
  is not waited for; a relative `PATH` entry is taken as it is; `volta` and `vp`
  are those of `PATH` also when the command is in another home of theirs.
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
- Muse (`muse.rs`): the newest release of its channel
  (`MUSE_CHANNEL`, Muse's two only), in Muse's own order (`1.4.4-R2` before
  `R10`). Its launcher updates itself when run with the variables that force it;
  a binary on its own, and one that mise holds, is left to its owner (of mise's
  nothing is said).
- `latest.rs`: the newest release, asked of whoever installed it (`npm`,
  `pnpm`, `bun`, `brew`, Claude's, fx's or Antigravity's release channel),
  kept for an hour. So is how it was installed, which an update finds out
  afresh.
- `run.rs`: one update at a time for an installation, not while one of its
  agents starts or writes a title, nor while Codex works (a turn of the others goes
  on with what it loaded, as upstream), with upstream's messages in the snapshot's `updateState`. The
  installer goes on when the client leaves, and is killed when the server stops,
  as upstream. A release that the model manifest rates broken or unsupported is
  not installed. Homebrew is asked again after the wait, and talia does not
  refresh it until `brew upgrade` has run. From the check for running work to
  the end no session of the installation's instances opens, and their idle
  agents are ended first (`talia-sessions/src/holds.rs`).
- A chosen version (`targetVersion`, the settings' "Install <version>"): only
  the one that the model manifest recommends and rates supported, only where npm,
  pnpm, Bun, Yarn, Volta or Vite+ installed the program (not mise), and by the
  same way as an update. It succeeds only if that version is what is found
  afterwards. `canInstallVersion` says for which installations. A failed one
  stays on show although the program is the newest.
- `machine_lock.rs`: upstream's lock under `$TMPDIR/t3code-provider-updates`,
  so that talia and T3 Code never replace one installation at once, and its work
  lease, which says that a server's agents work. talia holds one while a run or
  an awaited background task is open and a minute after, whatever its settings,
  and while it cannot read whether there is one. A folder that another server
  took for nobody's is neither renewed nor removed. Upstream's reader is run on
  talia's lease by an ignored test (`upstream_reads_the_lease_that_talia_holds`).
- Without the lock against other servers, which is when its folder cannot be
  made, an update that nobody asked for is dropped. Upstream's goes on.
- `auto.rs` (`ProviderAutoUpdate.ts`): five minutes after the start and then
  every half hour. A release is installed once it has been the newest for a day,
  only while nothing works here or in another server's lease, and asked again
  right before the installer runs; if it may not, the instances show what they
  showed before. A failed one is retried once, a day later. What was seen is in
  memory: a restart starts the day again. `tests/upstream/make-auto.mjs` records
  what upstream's sweep asks for.
- OpenCode stays within the installed generation, as upstream says: a 1.x is
  neither offered nor given a 2, which converts the shared database for good,
  and a 2 is never given a 1.x. mise's `opencode` is left to mise. Stricter than
  upstream: OpenCode's installer is told the release for a 2 too where it is
  known, and an OpenCode whose version cannot be read is not updated at all.
- `talia-providers` asks for the advisory after each check, without holding the
  check up, and serves the call. `talia-sessions` says whether an instance is at
  work (`Sessions::at_work`).
- Update checks switched off in the settings: nothing is asked.

## What is missing

- The mark that upstream's servers leave while they install (`installing-…` in
  the lock folder) is neither written nor waited for: a session can start while
  another server on the machine installs that program. Within one server
  sessions, titles and commit messages wait.
- Only an installation talia knows how to update is asked for a newer release,
  except fx's, Antigravity's, Pi's and mise's: upstream also says of the other
  providers' that a newer one is out.
- MacPorts (known for fx and Pi only) and Windows' package managers are not
  recognised.
- An update asked from the settings does not look at other servers' leases, as
  upstream's does not.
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
