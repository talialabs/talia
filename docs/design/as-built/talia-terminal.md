# talia-terminal

## What exists

- `terminal.open`, `attach`, `observe`, `write`, `resize`, `clear`, `close` and `subscribeTerminalMetadata`, with the running command of each shell (looked for every second while a shell runs).
- One pty per terminal, with upstream's choice of shell, folder, environment (provider instance included) and size. PTY reads have their own thread. Output is batched and bounded as `terminalOutputStream` does it; the acknowledgement window is in `talia-rpc`.
- History on disk under `<state>/logs/terminals`, upstream's file names, limits (5000 lines, 8 MiB) and escape-sequence filter. After a restart a terminal comes back with its history when it is opened.
- `terminal.cleanup` (thread deleted or archived) closes the thread's terminals and deletes their histories. A settled thread loses its idle shells. Removing a worktree closes nothing, as upstream.
- The kernel's `ScriptTerminals`: open, watch, write, close and close-if-idle for another crate's project script.

## Proof

`tests/upstream/regenerate.sh` runs upstream's own code under Node: 400 histories and 120 scenarios of output batching. The rest are upstream's `Manager.*` cases carried over by hand, on real `sh` shells.

## Differences from upstream

- Closing a terminal also ends what is left in the shell's session, except processes that ignore `SIGHUP`. Upstream ends the shell and leaves the rest to it.
- `portable-pty` adds `SHELL` from the password database if the environment has none.
- Terminals are listed in byte order, upstream uses `localeCompare`.
- The settlement reactor trusts the event's payload; upstream reads the thread again.

## Missing

- Nobody calls `ScriptTerminals` yet: `talia-launch` and `talia-vcs` still show the setup script as skipped.
- `has_active_subprocess` has no caller: talia has no automatic settlement.
- Upstream's `BROWSER` preview command, ACP managed binary folders, AppImage stripping, systemd scope and `oom_score_adj` wrapper, vendor CLI `PATH`, Codex shadow home, port discovery for dev servers.
- Recovery of a missing worktree on open. Time limits on the shell lookup and the process table.
- Not compared with upstream by running it: file names, shell candidates, environment (upstream does not export them), the settle script.

## Surprises

- Archiving queues `terminal.cleanup` too, not only deleting.
- Upstream limits the history in bytes but the sanitizer's pending text in UTF-16 units.
- A shell that has just started prints its prompt, which counts as activity: closing idle shells right after a start keeps it.
