# talia @VERSION@ for the Linux desktop, x64

The native app: a window onto a talia server, which is a download of its own. Early pre-release,
built from @COMMIT@; the web app in a browser does more. It needs glibc 2.35 or newer, an X11 or
Wayland desktop, Vulkan and fontconfig. On Debian and Ubuntu, what a desktop may lack:
`sudo apt install libvulkan1 mesa-vulkan-drivers libfontconfig1 libxkbcommon-x11-0`

- **Start:** run `talia serve` (on this machine, or on another one with
  `ssh -L 4773:127.0.0.1:4773 <machine>`), then `./talia-desktop`, and paste the link after
  `Pairing URL:` into the app.
- **A menu entry**, if you like one (`~/.local/bin` has to be on your `PATH`), from this folder:
  `install -D talia-desktop ~/.local/bin/talia-desktop`
  `install -Dm644 talia-desktop.svg ~/.local/share/icons/hicolor/scalable/apps/talia-desktop.svg`
  `install -Dm644 -t ~/.local/share/applications talia-desktop.desktop talia-desktop-url.desktop`
  then `update-desktop-database ~/.local/share/applications`, for `talia://` links and `.html` files.
- **Data:** the app keeps its sign-in in `~/.local/share/talia-desktop`. Threads and projects are
  the server's.
- **Update:** the app does not update itself. Quit it, unpack the newer download with
  `tar -xzf talia-desktop-linux-x64.tar.gz`, and put it in this folder's place.
- **Remove:** delete this folder, that data folder and the four files above.

Licences: LICENSE (talia), LICENSE-upstream (T3 Code), THIRD-PARTY.txt, and Rune's in the other
licence and notice files here.
