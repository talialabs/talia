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
- `talia-store`, `talia-server` (2): no file says which server owns a home.

Not looked into:

- `talia-mcp`, `talia-run`, `talia-session-effects`, `talia-claude` (2): a test
  does not end within 3 minutes.
- `talia-git` (2): names outside ASCII, and a large or binary diff, differ.
- `talia-claude` (1): skills come in another order.

The tests' own reasons that are left: BSD `wc` pads its numbers and the runner's
shell prints a banner (`talia-server`, `launches`, 4), and four cases of
`talia-git-actions` use GNU tools.

## The places that read `/proc` (T150, server.md row 99)

From `git grep -n /proc -- 'crates/*/src/*'` on `next` c7e9491ce; comments and
tests apart. "Cannot tell" means: nothing is removed and nothing is ended.

| # | Place | A person on a Mac gets (before T150) | Upstream on macOS | Done |
| - | --- | --- | --- | --- |
| a | `talia-vcs/src/at_risk.rs` (also `talia-storage` through it) | "cannot tell": no worktree and no old file is ever removed | removes without looking who works in the folder | open |
| b1 | `talia-claude-cli/src/process.rs` `kill_marked` (also `talia-pi/src/rpc.rs`, `talia-antigravity`, `talia-acp-registry`, which use it) | what left the agent's group outlives it and a force stop | the tree it polled with `ps`, and `ps -E` for the mark (`ClaudeAdapter.ts`) | open |
| b2 | `talia-codex-client/src/process.rs` `kill_marked`, `has_company` | the same, and the server does not know that an app-server is busy | `ps`, no mark | open |
| b3 | `talia-codex-client/src/watch.sh` | a killed server leaves the app-server's processes | nothing ends them | open |
| b4 | `talia-workflows/src/exec.rs` | answered since T146 (`sysinfo`) | - | to move to the shared helper |
| b5 | `talia-opencode/src/ledger.rs` | answered: `ps` (`OpenCodeServerLedger.ts`) | `ps` | none needed |
| c1 | `talia-terminal/src/process.rs` `table` | answered with `ps`, names are whole paths | `ps` (`Manager.ts`) | open: names |
| c2 | the same, `ignores_hangup` | reads nothing, so `nohup` programs of a closed terminal are ended too | ends only the shell | open |
| c3 | `talia-telemetry/src/servers` | answered with `lsof` and `ps` | the same | none needed |
| c4 | `talia-telemetry/src/monitor`, `procfs.rs` | answered through `sysinfo` | its native monitor | none needed |
| c5 | `talia-store/src/ownership.rs` `local_machine_id` | no file says which machine owns a home | the same: "Linux only; elsewhere no machine is recorded" (`serverOwnerMachine.ts`) | none needed, the test is Linux's |
| d1 | host names: `talia-config/src/lib.rs`, `discovery/machine.rs`, `talia-usage/src/lib.rs`, `talia-feedback/src/submit.rs` | `localhost` or nothing instead of the Mac's name | `os.hostname()` | open |
| d2 | `talia-web/src/environment.rs` | answered: `hostname`, `scutil` | the same | none needed |
| d3 | `talia-usage/src/physical.rs` (mount table) | to look at | | open |
| d4 | `talia-host`: `processes.rs`, `source.rs`, `limits.rs`, `mounts.rs`, `pressure/` | answered since T146 (`vm_stat`, `sysctl`, `sysinfo`); no host pressure | the same; upstream has pressure from its native monitor | to look at |
| d5 | `talia-host/src/export/sample.rs`, `stalls.rs` | the exported memory and processor time of the server, and the load beside a stall, are missing | `process.memoryUsage()`, `os.loadavg()` | open |
| d6 | `talia-triage/src/lib.rs`, `talia-documents/src/child.rs` and `service.rs`, `talia-preview`, `talia-host/src/keep_awake.rs` | answered or Linux on purpose (WSL, `/proc/self/exe`, no address-space limit) | | to look at |
| d7 | `talia-server/src/service.rs`, `talia-service`, `talia-agent-scope` | Linux on purpose (systemd, cgroups, OOM score); launchd and `lsof` on a Mac | the same | none needed |
| d8 | `talia-search/src/find/links.rs`, `talia-server/src/bootstrap.rs` | a list of paths, and a test | | none needed (bootstrap's test fails: see tests) |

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
