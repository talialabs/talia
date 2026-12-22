# Running talia

Build once, into `~/.local/share/talia`:

    scripts/package.sh

Start it, with the folder you work in:

    ~/.local/share/talia/talia serve ~/some/project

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

Nothing is installed: no service, nothing that starts by itself. To remove talia,
delete `~/.local/share/talia` and `~/.talia`.

What is missing is in `docs/design/as-built/`; the server names each call that nobody
answers yet in its output (`methods: missing …`).
