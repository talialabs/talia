# talia @VERSION@ for Mac (Apple silicon, macOS 13 or newer)

The native app, with a talia server inside it. Early pre-release, built from @COMMIT@; the web app in
a browser does more.

- **Install:** open `talia-mac-app-arm64.dmg` and drag talia to Applications. The `.zip` of the
  release holds the same app.
- **Open it the first time:** the notes of the release say whether it is signed. If it is not, then in
  a terminal:

      xattr -dr com.apple.quarantine /Applications/talia.app
      open /Applications/talia.app

- **Start:** it starts the server by itself. One on another machine is paired too: run `talia serve`
  there, `ssh -L 4773:127.0.0.1:4773 <machine>`, and paste the link after `Pairing URL:`.
- **Data:** the app keeps its sign-in in `~/Library/Application Support/talia desktop`. Threads and
  projects are the server's.
- **Update:** signed by talia's developer, the app fetches a newer version and restarts into it when
  you press; the server inside comes with it. Not signed, it only tells you: quit it and replace it.
- **Remove:** delete talia.app, that folder and, if it is there, `.talia.app.update` beside the app
  (hidden; it holds the version before).

Licences: LICENSE (talia), LICENSE-upstream (T3 Code), THIRD-PARTY*.txt, and in the app
(Contents/Resources) those of Rune, its fonts and grammars.
