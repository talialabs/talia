# talia @VERSION@, the server for macOS (Apple silicon)

talia is a server for the web app of T3 Code; the app is inside. Pre-release, built from @COMMIT@.
It needs `git` and an agent that is signed in, such as `claude` or `codex`. Less tried than on Linux:
worktrees and old files are never removed by themselves, a program that an agent left running can
outlive it, the terminals do not say what runs in them, and there are no process diagnostics.

- **Once, after unpacking:** it is not signed by a known developer, so macOS blocks it until you run
  `xattr -dr com.apple.quarantine .` in this folder.
- **Start:** `./talia serve`, then open the link after `Pairing URL:` (works once, for five minutes).
  Keep the terminal open, or run it in `tmux`.
- **As a service (launchd):** move this folder to `~/.local/share/talia-app`, then run
  `~/.local/share/talia-app/talia service install`.
- **Data:** `~/.talia` (`--base-dir` names another folder). Log: `~/.talia/userdata/logs/talia.log`.
- **From T3 Code:** `./talia import`, before the first start, copies your projects and threads.
  T3 Code is not changed.
- **Update:** `./talia update` fetches the newest release, checks it, installs it below
  `~/.local/share` (it needs `python3`, of Apple's command line tools) and says how to start it. A
  newer version keeps a copy of the database before it changes it; an older talia may not open the
  changed one.
- **Remove:** `./talia uninstall` removes the service, the command and what `./talia update` installed,
  and keeps your data. Then delete this folder, and `~/.talia` if you want the data gone (the worktrees
  that talia made are in it, with what is not saved elsewhere).

More: https://github.com/talialabs/talia/blob/main/docs/running.md
Licences: LICENSE (talia), LICENSE-upstream (T3 Code), THIRD-PARTY.txt (all else that is inside).
