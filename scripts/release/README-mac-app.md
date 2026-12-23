# talia @VERSION@ for Mac (Apple silicon, macOS 13 or newer)

The native app: a window onto a talia server, which is a download of its own. Early pre-release,
built from @COMMIT@; the web app in a browser does more.

- **Open it the first time:** the notes of the release say whether it is signed. If it is not, then in
  a terminal, in the folder with the downloaded zip:

      ditto -x -k talia-mac-app-arm64.zip .
      xattr -dr com.apple.quarantine talia-mac-app-arm64/talia.app
      open talia-mac-app-arm64/talia.app

  If Safari has unpacked the zip already, leave out the first line.

- **Start:** run `talia serve` (on this Mac, or on another machine with
  `ssh -L 4773:127.0.0.1:4773 <machine>`), and paste the link after `Pairing URL:` into the app.
- **Data:** the app keeps its sign-in in `~/Library/Application Support/talia desktop`. Threads and
  projects are the server's.
- **Update:** the app does not update itself. Quit it and replace it with the newer one.
- **Remove:** delete talia.app and that folder.

Licences: LICENSE (talia), LICENSE-upstream (T3 Code), THIRD-PARTY.txt, and in the app
(Contents/Resources) those of Rune, its fonts and grammars.
