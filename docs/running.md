# Running talia

Build once, into `~/.local/share/talia-app`:

    scripts/package.sh

`--web <directory>` packs another built web app than upstream's. A folder may follow, for
another place.

To check a package before using it, `scripts/acceptance [folder]` walks through its web
app in a headless browser, on a temporary home and data: once with a scripted agent, once
with the real `claude`.

Start it, with the folder you work in:

    ~/.local/share/talia-app/talia serve ~/some/project

It prints a pairing URL. Open it in a browser on the same machine; the link works
once, and the browser stays signed in, over restarts too. Ctrl+C stops the server.
To sign in another browser, start it again: each start prints a new link.

- `talia` without `serve` also opens the browser and makes a project of the folder.
- Data is in `~/.talia` (`--base-dir` names another folder). The server neither reads
  nor writes `~/.t3`: what an installed T3 Code has shows up here only after an import.
- The port is 4773, or a free one when that is taken; `--port` fixes it. A browser is
  signed in per port.
- Only this machine can reach it. For another device give an address of a network you
  trust: `--host <address>`. It is plain HTTP.
- `talia --help` lists the other options.

## With the projects and threads of T3 Code

1. Stop talia (Ctrl+C). T3 Code can go on running.
2. `~/.local/share/talia-app/talia import`, or `talia import --replace` when talia already
   has data; that is kept in `~/.talia/userdata.backup-<time>`.
3. Read what it prints: what was stopped in the copy, which secrets have to be entered
   again, what was left out.
4. Start talia as above and open the link it prints.
5. To go back, just use T3 Code: it has all it had, and there is nothing to undo.

It is a copy of one moment. What either app does afterwards the other does not see, except
in what both work with:

- Project folders and worktrees are the same ones. Two agents in one folder get in each
  other's way as two threads of one app would. talia removes no worktree that it was given
  by the import; do that in T3 Code.
- Claude's sessions: the first message in an imported thread goes on in a copy of the
  session (`--fork-session`), so both apps can continue the same thread, each its own way.
- Turns that ran, queued messages, scheduled tasks, pull request watches and delegated
  tasks go on in T3 Code only. In the copy such a turn ended with "Server restarted", and
  scheduled tasks are switched off.

`--from` and `--to` name other folders than `~/.t3` and `~/.talia`. A second `--replace`
starts again from what T3 Code has then.

## What agents get

Agents run as you: talia starts the installed `claude` with your login, settings,
hooks, plugins and MCP servers, and by default a thread has full access. So far talia
was tried with the real `claude` only without the user's settings, hooks, plugins and
MCP servers (`crates/talia-server/tests/web/walk --real-claude`).

They also get the environment of the shell that started talia, as with upstream's server.
What is set there counts, above all these:

- `CLAUDE_CONFIG_DIR`: the default Claude account uses the login and settings of that
  folder instead of `~/.claude`, unless the account has a folder in talia's settings.
- `ANTHROPIC_API_KEY` and other variables that `claude` reads itself, and `PATH`, which
  decides which `claude`, `git` and `gh` are run.

A shell inside another agent's session often has such variables set. To start without
them:

    env -i HOME="$HOME" PATH="$PATH" TERM="$TERM" LANG="$LANG" SHELL="$SHELL" \
      ~/.local/share/talia-app/talia serve ~/some/project

Nothing is installed: no service, nothing that starts by itself. To remove talia,
delete `~/.local/share/talia-app` and `~/.talia`. (`~/.local/share/talia` holds the Node
installs of the development tools.)

What is missing is in `docs/design/as-built/`; the server names each call that nobody
answers yet in its output (`methods: missing …`).
