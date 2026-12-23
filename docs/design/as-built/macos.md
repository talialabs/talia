# talia on macOS

`.github/workflows/macos.yml` builds the workspace and runs its tests on a Mac:
on `main` when `crates/`, `Cargo.lock` or the workflow changes, and on
`ci-mac/<name>` for a try. No Mac of a person was used. GitHub had no ARM
runner to give on Dec 22 2026, so all of this is from an Intel one
(`macos-15-intel`); the workflow asks for ARM.

Processes, their folders and their marks are asked of one helper,
`talia-mac`: the list of `ps` (which is setuid root, so it has all), folders and
environments from the kernel through `sysinfo`. **Cannot tell** is "leave it
alone": a folder is deleted and a process ended only when the Mac has positively
said so. Linux does as before.

The tests prove less than a person's Mac would: GitHub's Macs run with System
Integrity Protection off (`csrutil status` says "disabled", Dec 23 2026), so
they show the environment of Apple's own programs too. A Mac with it on does
not.

## What stays alive on a Mac and is ended on Linux

- Apple's own programs (`/bin/sh`, `zsh`, `bash`, `sleep`, `git`, `perl`) that
  left the agent's group: their environment is hidden, so the mark is not seen.
  A loop that Apple's shell runs in a session of its own lives on; a `node` that
  it started is found.
- An app that an agent opened (`open -a`), and what that app started: it is the
  person's, as upstream has it (`selectMarkedMacOsDescendants`).
- What ignores the hang-up of a closed terminal: it gets HUP and CONT only.
  Upstream ends only the shell there.
- A marked process with an empty argument can hide part of its environment from
  `sysinfo`, and with it the mark.

## What keeps a folder on a Mac

Every process of the same user whose folder is not told (one with a folder that
was deleted under it may be such a one). Programs of other users, `sudo` too,
are not counted, as on Linux.

## The places that read `/proc` (T150, server.md row 99)

From `git grep -n /proc -- 'crates/*/src/*'` on `next` c7e9491ce; comments and
tests apart.

| # | Place | A person on a Mac got before T150 | Upstream on macOS | Now |
| - | --- | --- | --- | --- |
| a | `talia-vcs/src/at_risk.rs` (also `talia-storage` through it) | "cannot tell": no worktree and no old file was ever removed | removes without looking who works in the folder | looks, through `talia-mac` |
| b1 | `talia-claude-cli/src/process.rs` `kill_marked` (also `talia-pi`, `talia-antigravity`, `talia-acp-registry`) | what left the agent's group outlived it and a force stop | the tree it polled with `ps`, and `ps -E` for the mark | ended by the mark, but an app that was opened |
| b2 | `talia-codex-client/src/process.rs` `kill_marked`, `has_company` | the same, and a busy app-server was not known | `ps`, no mark | the same as b1; busy is known |
| b3 | `talia-codex-client/src/watch.sh` | a killed server left the app-server's processes | nothing ends them | ended, by the same rules |
| b4 | `talia-workflows/src/exec.rs` | answered (`sysinfo`) | - | through `talia-mac` |
| b5 | `talia-opencode/src/ledger.rs` | answered: `ps` | `ps` | unchanged |
| c1 | `talia-terminal/src/process.rs` `table` | answered with `ps`, names are whole paths | `ps` | unchanged: the name is taken from the path |
| c2 | the same, `ignores_hangup` | read nothing, so `nohup` programs of a closed terminal were ended too | ends only the shell | HUP and CONT only |
| c3 | `talia-telemetry/src/servers` | answered with `lsof` and `ps` | the same | unchanged |
| c4 | `talia-telemetry/src/monitor`, `procfs.rs` | answered through `sysinfo` | its native monitor | unchanged |
| c5 | `talia-store/src/ownership.rs` `local_machine_id` | no file says which machine owns a home | the same: "Linux only" (`serverOwnerMachine.ts`) | unchanged |
| d1 | host names: `talia-config`, `talia-usage`, `talia-feedback` | `localhost` or nothing instead of the Mac's name | `os.hostname()` | the Mac's name |
| d2 | `talia-web/src/environment.rs` | answered: `hostname`, `scutil` | the same | unchanged |
| d3 | `talia-usage/src/physical.rs` (mount table) | nothing: it names folders of WSL's drives | the same | unchanged |
| d4 | `talia-host`: `processes.rs`, `source.rs`, `limits.rs`, `mounts.rs`, `pressure/` | answered (`vm_stat`, `sysctl`, `sysinfo`); no host pressure | the same; upstream has pressure from its native monitor | unchanged |
| d5 | `talia-host/src/export/sample.rs`, `stalls.rs` | no memory and processor time of the server, no load beside a stall | `process.memoryUsage()`, `os.loadavg()` | through `sysinfo` |
| d6 | `talia-triage`, `talia-documents`, `talia-preview`, `talia-host/src/keep_awake.rs` | answered or Linux on purpose (WSL, `/proc/self/exe`, no address-space limit) | | unchanged |
| d7 | `talia-server/src/service.rs`, `talia-service`, `talia-agent-scope` | Linux on purpose (systemd, cgroups, OOM score); launchd and `lsof` on a Mac | the same | unchanged |
| d8 | `talia-search/src/find/links.rs`, `talia-server/src/bootstrap.rs` | a list of paths; a closed bootstrap descriptor was an error | none | the second is none, as on Linux |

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
