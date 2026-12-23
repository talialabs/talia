# talia @VERSION@ for Linux, @ARCH@

talia is a server for the web app of T3 Code; the app is inside. Pre-release, built from @COMMIT@.
It runs with glibc 2.34 or newer (Ubuntu 22.04, Debian 12, Fedora 35, RHEL 9, and later) and needs
`git` and an agent that is signed in, such as `claude` or `codex`.

- **Start:** `./talia serve`, then open the link after `Pairing URL:` (works once, for five minutes).
- **From another computer:** first `ssh -L 4773:127.0.0.1:4773 <machine>`, then open the link there.
- **Data:** `~/.talia` (`--base-dir` names another folder). Log: `~/.talia/userdata/logs/talia.log`.
- **From T3 Code:** `./talia import`, before the first start, copies your projects and threads.
  T3 Code is not changed.
- **As a service (systemd):** `scripts/install .` puts it into `~/.local/share/talia-app`, then run
  `~/.local/share/talia-app/talia service install`.
- **Update:** `./talia update` fetches the newest release, checks it, installs it below
  `~/.local/share` (it needs `python3`) and says how to start it; the service it restarts, after a
  question. A newer version keeps a copy of the database before it changes it; an older talia may
  not open the changed one. Your agents update as before, or under Settings → Providers.
- **Remove:** `./talia uninstall` removes the service, the command and what `./talia update` installed,
  and keeps your data. Then delete this folder, and `~/.talia` if you want the data gone (the worktrees
  that talia made are in it, with what is not saved elsewhere).
- **On a new computer,** once talia is public (the script at that address can be read first):
  `curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/talialabs/talia/main/scripts/get | sh`

More: https://github.com/talialabs/talia/blob/main/docs/running.md
Licences: LICENSE (talia), LICENSE-upstream (T3 Code), THIRD-PARTY.txt (all else that is inside).
