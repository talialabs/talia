# Trying agent scopes on a real systemd

The automatic tests use scripts instead of a real one. On 2026-12-23 `crates/talia-service/tests/trial/run-protect`
did the steps below, but not 11, on a rented machine with Ubuntu 24.04 (systemd 255, kernel 6.8, 30 GB, swap), with
a stand-in for Claude: see the end. To do it by hand: needs Linux with a user session (`echo $XDG_RUNTIME_DIR` prints a folder). Use a
home for the trial, not `~/.talia`. Nothing below names a unit of another program; look before you stop anything.

1. Start: `talia serve --base-dir ~/talia-trial`, with `TALIA_AGENT_SCOPES` not set. The log says "Agent scopes are on" with the
   limits, or "Agent scopes are off:" and why.
2. `systemctl --user show app-talia-agents.slice -p MemoryHigh -p MemoryMax`: the limits of the log.
3. Send a Claude thread a message, then `systemd-cgls --user-unit app-talia.slice`: one `talia-claude-….scope`
   below `app-talia-agents-….slice`, with `claude` in it. The same with a Codex thread and any other agent you use.
4. Have the Claude thread run `env -u T3CODE_CLAUDE_CLI setsid sleep 1000 &`, then stop the session: the scope is
   gone, and so is `sleep`. Without the variable, which marks what an agent started, talia cannot find `sleep` by
   itself, so only the scope can have ended it.
5. Out of memory, only for one scope, not the machine: while a Claude turn runs,
   `systemctl --user set-property --runtime talia-claude-….scope MemoryMax=50M MemorySwapMax=0`. The thread shows
   "Killed: out of memory.", and a moment later `systemctl --user --failed` lists no `talia-…`.
6. Force stop a running turn: the scope is gone at once, and the next message starts a new one.
7. Have the Claude thread run the command of step 4 again, then `kill -9` the server's process (its id is in the
   log or `ps`) and wait ten seconds: `claude` ends by itself, `sleep` stays. Start the server again as in 1: the
   log says "Stopping agents left by a previous server", and `sleep` is gone.
8. Start a second server on the same folder while the first runs: it refuses, and the first one's agents go on.
9. Open two terminals: `systemd-cgls --user-unit app-talia.slice` shows two `talia-terminal-….scope` directly in
   `app-talia-agents.slice`. In one run `nohup sleep 1000 &`, then close it: its scope stays with `sleep` alone, and
   the other terminal goes on. Repeat the end of step 7: this `sleep` is still there after the start. End it with
   `kill`; the scope is gone then.
10. Open a page in the preview without the desktop app: `talia-preview-browser-….scope` is in the slice of step 3, the
   page is drawn, and the scope is gone when the server is stopped (for an incognito tab: when it is closed).
11. While an agent runs, `systemctl --user set-property --runtime app-talia-agents.slice MemoryHigh=300M`: the app
   should soon warn about memory and name the agent. The next start of an agent does not put the limit
   back; a new start of the server does.

Undo: stop the server, then stop the slice of step 3, by its whole name:

    systemctl --user stop app-talia-agents-<the 12 characters of step 3>.slice
    rm -r ~/talia-trial

Only when no other talia of yours runs, because these end the agents of all of them:

    systemctl --user stop app-talia.slice
    systemctl --user reset-failed 'talia-*.scope'

The limits stay until the next boot, on talia's two slices only; with scopes turned off nothing runs in those. Do not
use `systemctl --user revert` or `daemon-reload` to take them away: both have the user's systemd load its units
again, and that switches off what systemd-oomd watches for everything the user runs (systemd/systemd#43174).

## What was seen

Steps 1 to 10 went as described, 10 after a repair (scopes were then off unless `TALIA_AGENT_SCOPES=1`). In numbers, and where there was more to see:

- The limits were `MemoryHigh` 24.6 GiB and `MemoryMax` 26.6 GiB, the slice's as in the log; weight 10 for
  processor and disk. Agents, their commands, terminals and the browser had the OOM score 300, the server 200.
- 5: with 60 MB for one agent's scope and no swap, a command of the agent that took 300 MB ended that agent alone.
  Its thread said "Killed: out of memory.", its next message started a new agent. The same in a terminal ended that
  terminal alone. The server kept its process id, the other agent worked on, and `systemctl --user --failed` was
  empty, also for the terminal.
- 7: after `kill -9` the service came back by itself, ended what the first agent had left, and went on with its turn.
- **10 failed at first.** Chrome moved itself, a second after its start, to a scope of its own directly in
  `app.slice`, with no limit. talia now starts it without the D-Bus address with which it asks systemd for that, and
  it stays. A Chrome that was started in a *terminal* still leaves, and one of an agent will too.
- Without a scope, in the server's group: `claude --version` and the short start of `claude` that asks which models
  and commands there are, as upstream's, and one small shell for each agent that ends it with the server. While the
  server is protected they get the score 300 from it.
- `service protect` and `--undo`: `docs/design/as-built/talia-service.md`.

### With scopes on by default

Later on 2026-12-23, on another machine with Ubuntu 24.04 (systemd 255, 30 GB, swap) on which other work ran, with
the same stand-in for Claude, a server started by hand and a home and data folder of its own.

- `TALIA_AGENT_SCOPES` empty: the agent answered, no unit of talia was made and no limit set.
- `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` not set: the agent answered; one line, "Agent scopes are off:
  XDG_RUNTIME_DIR is not set". `XDG_RUNTIME_DIR` an empty folder: the same with "no systemd user manager".
- The variable not set: 1 to 4, 6 (the scope was gone 0.3 s after the call) and 7 as described.
- 11: the program that had left the agent took 600 MB and went on touching them. About five seconds after it began,
  the memory level of what `subscribeServerConfig` streams was `elevated`, with that thread first of the heaviest
  agents (`"threadId":"t11","agent":"claude","memoryBytes":335544320`). The start of another agent left
  `MemoryHigh` at 300 MB, and so did the end of the server; its next start put it back to the 24.6 GiB of the log.
  The web app was not looked at, and the program was not watched until the warning ended.
- Before and after, `systemctl --user list-units --all` differed in nothing.
- The machine still had the files of the limits from the first trial, in
  `$XDG_RUNTIME_DIR/systemd/user.control/app-talia*.d/`, with no unit of talia: as said above, they stay until the
  next boot.

Not tried: another agent than Claude, a real Claude, a machine whose own memory runs out (only a limit of talia's
was reached), a machine without swap, with cgroups v1 or without systemd, a container, a reboot.
