# talia @VERSION@ for the Linux desktop, x64

The native app, `talia-desktop`, with a talia server beside it, `talia`. Early pre-release, built from
@COMMIT@; the web app in a browser does more. It needs glibc 2.35 or newer, an X11 or Wayland desktop,
Vulkan, fontconfig, `git`, and an agent that is signed in, such as `claude` or `codex`. On Debian and Ubuntu, what may
be missing: `sudo apt install git libvulkan1 mesa-vulkan-drivers libfontconfig1 libxkbcommon-x11-0 procps`.
HTML files run as in a browser with `libwebkit2gtk-4.1-0` (Fedora: `webkit2gtk4.1`); without it the app draws them itself.
That, and browser tabs on this computer (Settings, Browser), only inside WebKit's sandbox, which also needs
`bubblewrap` and `xdg-dbus-proxy`; MCP apps run without it too. Where it does not start, as on a new Ubuntu 24.04, the app
draws HTML files itself, the server's browser has the tabs, and the app says what to do.

- **Start:** `./talia-desktop`. It starts the server by itself when none runs here. One on another machine is paired too:
  run `talia serve` there, `ssh -L 4773:127.0.0.1:4773 <machine>`, and paste the link after `Pairing URL:`.
- **Keep both programs in one folder,** one that is yours to write in. For a menu entry (`~/.local/bin` has to be on
  your `PATH`), from this folder:
  `mkdir -p ~/.local/bin && ln -s "$PWD/talia-desktop" ~/.local/bin/talia-desktop`
  `install -Dm644 talia-desktop.svg ~/.local/share/icons/hicolor/scalable/apps/talia-desktop.svg`
  `install -Dm644 -t ~/.local/share/applications talia-desktop.desktop talia-desktop-url.desktop`
  then `update-desktop-database ~/.local/share/applications`, for `talia://` links and `.html` files.
- **Data:** the app's sign-in is in `~/.local/share/talia-desktop`, threads and projects are in `~/.talia`.
- **Update:** the app fetches a newer version and, when you press, restarts into it; the server beside it is replaced
  with it. Where it cannot, it tells you: quit it, unpack the newer download, and put it in this folder's place.
- **Remove:** delete this folder, the four files above, and those two data folders if you want the data gone
  (`~/.talia` also holds the worktrees that talia made).

Licences: LICENSE (talia), LICENSE-upstream (T3 Code), THIRD-PARTY*.txt, and Rune's in the other files here.
