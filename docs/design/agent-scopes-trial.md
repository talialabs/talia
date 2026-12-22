# Trying agent scopes on a real systemd

No test has ever used a real one. Needs Linux with a user session (`echo $XDG_RUNTIME_DIR` prints a folder). Use a
home for the trial, not `~/.talia`. Nothing below names a unit of another program; look before you stop anything.

1. Start: `TALIA_AGENT_SCOPES=1 talia serve --base-dir ~/talia-trial`. The log says "Agent scopes are on" with the
   limits, or "Agent scopes are off:" and why.
2. `systemctl --user show app-talia-agents.slice -p MemoryHigh -p MemoryMax`: the limits of the log.
3. Send a Claude thread a message, then `systemd-cgls --user-unit app-talia.slice`: one `talia-claude-….scope`
   below `app-talia-agents-….slice`, with `claude` in it. The same with a Codex thread.
4. Let the agent run `setsid sleep 1000 &`, then settle or stop the session: the scope is gone, and so is `sleep`.
5. Out of memory, only for one scope, not the machine: while a Claude turn runs,
   `systemctl --user set-property --runtime talia-claude-….scope MemoryMax=50M MemorySwapMax=0`. The thread shows
   "Killed: out of memory.", and a moment later `systemctl --user --failed` lists no `talia-…`.
6. Force stop a running turn: the scope is gone at once, and the next message starts a new one.
7. `kill -9` the server's process (its id is in the log or `ps`), start it again as in 1: the log says "Stopping
   agents left by a previous server", and `claude` of the first is gone.
8. Start a second server on the same folder while the first runs: it refuses, and the first one's agents go on.

Undo: stop the server, then

    systemctl --user stop app-talia.slice
    systemctl --user reset-failed 'talia-*.scope'
    systemctl --user revert app-talia.slice app-talia-agents.slice
    rm -r ~/talia-trial

The third takes the limits away, which are set until the next boot. Without the variable talia does not use systemd.
