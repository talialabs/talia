# Trying agent scopes on a real systemd

No test has ever used a real one. Needs Linux with a user session (`echo $XDG_RUNTIME_DIR` prints a folder). Use a
home for the trial, not `~/.talia`. Nothing below names a unit of another program; look before you stop anything.

1. Start: `TALIA_AGENT_SCOPES=1 talia serve --base-dir ~/talia-trial`. The log says "Agent scopes are on" with the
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

The limits stay until the next boot, on talia's two slices only; without the variable nothing runs in those. Do not
use `systemctl --user revert` or `daemon-reload` to take them away: both have the user's systemd load its units
again, and that switches off what systemd-oomd watches for everything the user runs (systemd/systemd#43174).
