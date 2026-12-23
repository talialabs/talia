# talia on macOS

`.github/workflows/macos.yml` builds the workspace and runs its tests on a Mac:
on `main` when `crates/`, `Cargo.lock` or the workflow changes, and on
`ci-mac/<name>` for a try. No Mac of a person was used. GitHub had no ARM
runner to give on Dec 22 2026, so all of this is from an Intel one
(`macos-15-intel`); the workflow asks for ARM.

The workspace builds. Of 2,002 tests 1,880 passed on the first run. What the
tests of `talia-server`, `talia-git-actions` and `talia-import` ran into for
their own reasons is fixed (the temporary folder is reached through a link,
there is no `/proc` and no GNU tool); 68 still fail.

## What does not work, by crate

What a person would meet:

- `talia-vcs`, `talia-storage` (27 tests): whether a program runs in a folder is
  read from `/proc`, so the answer is "cannot tell" and no worktree and no old
  file is ever removed.
- `talia-claude-cli`, `talia-codex-client`, `talia-antigravity`, `talia-server`
  (8): a process that left its group is not found, so it outlives the agent and
  a force stop. Some of these tests also need `setsid`, which macOS has not.
- `talia-terminal` (9): what runs in a terminal is read from `/proc`.
- `talia-host` (2): the resource and process diagnostics say they are Linux only.
- `talia-store`, `talia-server` (2): no file says which server owns a home.

Not looked into:

- `talia-mcp`, `talia-run`, `talia-session-effects`, `talia-claude` (2): a test
  does not end within 3 minutes.
- `talia-git` (2): names outside ASCII, and a large or binary diff, differ.
- `talia-claude` (1): skills come in another order.

The tests' own reasons that are left: BSD `wc` pads its numbers and the runner's
shell prints a banner (`talia-server`, `launches`, 4), and four cases of
`talia-git-actions` use GNU tools.

## Installing and the service

`scripts/package.sh` and `scripts/install` work on a Mac: they use no GNU tool,
and `lsof` says what runs from a folder. `talia service` uses launchd, see
`talia-service.md`, "On a Mac".

## Memory

`talia-server/tests/it/memory.rs`: 3,000 threads in 60 projects, without
messages, in a new home; the server is started again and the list is read ten
times over the socket, as a browser does. A release build without link-time
optimisation, one run on each.

| The server, in MB | macOS, footprint | macOS, resident | Linux, resident |
| --- | ---: | ---: | ---: |
| Started | 32 | 41 | 70 |
| After 1 list | 32 | 73 | 124 |
| After 5 | 31 | 107 | 162 |
| After 10 | 29 | 113 | 162 |
| At most | 54 | | |

The footprint is what Activity Monitor shows: macOS takes freed memory back
without a setting. The resident set also counts what was freed and not yet
taken. Linux has the two pools of `talia-memory`.
