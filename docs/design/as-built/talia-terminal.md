# talia-terminal

## What exists

- `terminal.open`, `attach`, `observe`, `write`, `resize`, `clear`, `close` and `subscribeTerminalMetadata`, with the running command of each shell (looked for every second while a shell runs).
- One pty per terminal, with upstream's choice of shell, folder, environment (provider instance included) and size. `BROWSER` is a script in `<state>/bin` that runs `talia browser open` (not on macOS), unless someone chose a browser. PTY reads have their own thread. Output is batched and bounded as `terminalOutputStream` does it; the acknowledgement window is in `talia-rpc`.
- History on disk under `<state>/logs/terminals`, upstream's file names, limits (5000 lines, 8 MiB) and escape-sequence filter. After a restart a terminal comes back with its history when it is opened.
- At the end of `PATH`: the folders of the agents this server installed, in every terminal, and in a sign-in terminal of Claude, Antigravity or a Codex of the machine's `~/.local/bin`, where the vendors' install scripts put them.
- `terminal.cleanup` (thread deleted or archived) closes the thread's terminals and deletes their histories, and releases its device claims (`ThreadDeviceClaims`, `talia-devices`); either failing tries the effect again. A settled thread loses its idle shells. Removing a worktree closes nothing, as upstream.
- Opening holds the worktree (`FolderLeases::open_terminal`, `talia-vcs`) until the shell runs: it waits for a removal and then says that the folder is gone. A stopping server does not wait.
- The kernel's `ScriptTerminals`: open, watch, write, close, delete and close-if-idle for another crate's project script.

## Proof

`tests/upstream/regenerate.sh` runs upstream's own code under Node: 400 histories and 120 scenarios of output batching. The rest are upstream's `Manager.*` cases carried over by hand, on real `sh` shells.

## Differences from upstream

- Closing a terminal also ends what is left in the shell's session, except processes that ignore `SIGHUP`. Upstream ends the shell and leaves the rest to it.
- `portable-pty` adds `SHELL` from the password database if the environment has none.
- Ctrl+C, Ctrl+Z or Ctrl+\ typed alone drops the output that still waits for the client who typed it, if that is over 256 KiB and at least twice the history. The client gets a new snapshot, as after an overflow, so it sees the prompt at once and not after up to 8 MiB. Upstream sends all of it first. This holds only while the terminal reads whole lines and turns these keys into signals (`ICANON` and `ISIG`), read before the write. A program that reads key by key (an agent's CLI, `vim`, `less`, a shell's prompt) may have set the alternate screen, bracketed paste or the mouse before the oldest line kept, and a snapshot would lose that. So nothing changes for programs inside `ssh` or `tmux`, which read key by key here.
- Terminals are listed in byte order, upstream uses `localeCompare`.
- What a shell runs in its own process group while it is in front (its startup files, its prompt) makes it busy only when two looks in a row see the same process, or after five looks at ever other ones (a typed loop of `$(…)`, or startup files that take several seconds). Upstream says so at the first look, and a second press of an action within that second gets a second shell. Settling and closing look for themselves and stay as careful as upstream.
- The settlement reactor trusts the event's payload; upstream reads the thread again.

## Missing

- `has_active_subprocess` and `close_on_settle` are also asked by `talia-settlement`, which types settle scripts
  through `talia-vcs` into `settle-…` terminals; closing on settle leaves those alone.
- Upstream's `BROWSER` preview command, AppImage stripping, `oom_score_adj` wrapper, port discovery for dev servers.
- Time limits on the shell lookup and the process table.
- Not compared with upstream by running it: file names, shell candidates, environment (upstream does not export them), the settle script.

- Before a shell starts, `WorktreeRestore::unfinished` is asked for its folder. A reason comes as the session's `error`, like a shell that did not start, since upstream's terminal errors carry no free text.

## Surprises

- Archiving queues `terminal.cleanup` too, not only deleting.
- Upstream limits the history in bytes but the sanitizer's pending text in UTF-16 units.
- A shell that has just started prints its prompt, which counts as activity: closing idle shells right after a start keeps it.

## What the redesigned web app reads

- `lastCommandExitCode` of a terminal, from the shell integration's marks
  (OSC 133;D and 633;D). A shell without the integration says nothing.
