# talia-editors

Opening a file or folder in an editor or the file manager of the server's machine
(upstream's `process/externalLauncher.ts`).

## What exists

- `shell.openInEditor`, with upstream's errors.
- `availableEditors`, `shellRevealInFileManager` and `shellRevealInFileManagerKind` in the
  server config. A client that asks for the config starts a look, at most one a minute; what
  changed goes as `discoveryUpdated`.
- Upstream's table of editors and its ways of finding one: PATH, Toolbox scripts, installed
  folders and macOS bundles, the Zed and Cursor version probes.
- Linux without a display variable: the desktop session's variables come from systemd, and a
  file is revealed through the file manager's `ShowItems`.
- `tests/upstream/record.sh` runs upstream's launcher on the machines of `worlds.json`.

## What is missing

- Windows and WSL.
- An AppImage's environment is not taken back out of what is started.
- A client without `discoveryDeltas` is not told of a later change until it asks again
  (upstream sends it a whole snapshot).
