# talia-service

`talia service install | status | restart | stop | uninstall`: the server as a systemd service of the
user. Upstream: `cli/service.ts`, `cloud/bootService.ts`. How a person uses it: `docs/running.md`,
"As a service".

## What exists

- `unit.rs`: the unit file, written and read back. `ExecStart` is the only place where the options are;
  a unit that does not read back is left alone and named. Values are quoted for systemd (`%`, `$`, `"`,
  `\`), and a control character is refused, so that no value can add a line.
- `systemd.rs`: every call of `systemctl --user`, `loginctl show-user` and `journalctl --user`. Never
  `sudo`, never another unit.
- `server.rs`: the record `server-runtime.json`, the ownership lock, the last errors of the log, the
  program of a process.
- `lib.rs`: the commands and what they say.
- In `talia-server`: `options.rs` reads the options of `install` with the server's own parser and
  without the shell's variables; `service.rs` says what the process is; `--service` is how the unit
  starts the server.

**What it changes on a machine:** `~/.config/systemd/user/talia.service` (the folder is the manager's
own answer, not the shell's `XDG_CONFIG_HOME`), the link that enables it, and whether it runs.

**`--service`:**
- No pairing link is made or printed: the output is the system's journal, which members of `adm` read.
  `talia pair` makes one when somebody asks.
- Once the log file is open, nothing is logged to the output, because only the file has secrets cut out.
- An address of `--host` that the machine does not have yet (a VPN that comes up later) is waited for.

**The unit:** `Restart=always` after 5 s, and after five ends in 15 minutes it stays down (upstream: in 5
minutes, which a server that needs a minute to fail never reaches). Exit 78, another server has the
folder, is not tried again. `KillMode=mixed`: the server ends its agents itself, what is left is killed.
`OOMPolicy=continue`: a killed agent does not end the server.

**Order of `install`:** program, web app, unit text, lingering, another data folder, the lock, the port;
then write, `daemon-reload`, `enable`, `restart`, and wait for the record with the process's id. When the
start fails, the service is stopped, so that it does not go on trying, and the log's errors are shown.

## Where it differs from upstream

- The unit runs the server itself through the link `~/.local/share/talia-app`. Upstream has a launcher
  between them that updates the server from the web app and goes back when the new one fails.
- Upstream turns lingering on by itself where it can. talia says the command.
- Upstream's service prints its pairing link into its log.
- `install` takes all options from its command line; upstream's come from `service.env` and flags of `up`.
  `service.env` in the data folder also exists here, read by systemd (`EnvironmentFile`), not by talia.
- After `daemon-reload` upstream's script gives systemd-oomd its watch back (`RESTORE_OOMD_WATCH`). Kept
  word for word: without it, installing talia would switch off that protection for T3 Code as well.

## Missing

In the order in which a person would miss it:

1. An update from the web app, with the way back when the new version does not start (`service update`,
   `serviceLauncher.ts`, `serverInstallation`). talia has no releases yet.
2. macOS (launchd). There, `talia service` says that it needs systemd.
3. `talia up`, which asks how other devices reach the server, and `--lan` for the service.
4. `service protect` and the memory settings of the unit (`MemoryLow`, `OOMScoreAdjust`, the weights): the
   memory limit has another owner.
5. After an update that changes the unit itself, only `service install` writes the new one.
6. A failed `install` over a working service does not put the old options back.
7. Windows.

## Proof

- `tests/it`: every command against a scripted `systemctl` and `loginctl`, in a temporary home. The
  programs are found by a `PATH` of the test's own, so the machine's systemd is never asked.
- `crates/talia-server/tests/it/service.rs`: the real server with `--service`.
- `tests/trial/run`: the real systemd, on a machine to throw away. It refuses to run where T3 Code or
  talia is installed, and removes everything. See its head.

## What surprised me

- `systemctl restart` is one job of the manager, so `talia service restart` in a terminal inside talia
  works although it is killed on the way. `uninstall` would be killed half way and is refused there.
- systemd takes `~/.local/share/talia-app/talia` through the link at each start, and the server resolves
  it once, so a switched link changes nothing until the restart.
