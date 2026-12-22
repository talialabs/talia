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
- Data is in `~/.talia` (`--base-dir` names another folder). `~/.t3` is neither read
  nor written, so nothing of an installed T3 Code shows up here.
- The port is 4773, or a free one when that is taken; `--port` fixes it. A browser is
  signed in per port.
- Only this machine can reach it. For another device give an address of a network you
  trust: `--host <address>`. It is plain HTTP.
- `talia --help` lists the other options.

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
