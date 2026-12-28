# Native app: cookies of another browser

Upstream: `apps/desktop/src/preview/BrowserImport`, `docs/user/browser-import.md`. Ours:
`native/crates/client/src/browser_import.rs` and its folder. The parts for Windows are left out.

**Reading** (`list_now`, `read_now`). `tests/upstream/browser_import.mjs` runs upstream's whole importer on
made-up homes, with stand-ins for Electron's store, the Keychain and the keyring's helper; the test makes
the same homes and compares listing, cookies, reasons and which key was asked for.

Unlike upstream:

- No copy of the database is made. Upstream reads from one in a temporary folder (`VACUUM INTO`); here all is
  read in one transaction of a read-only connection, so no cookie lies on the disk a second time and nothing
  is left after a crash. What SQLite puts beside a WAL database while it is read is the same in both.
- Whether a Firefox holds `.parentlock` is asked with `F_GETLK`. Upstream takes the lock for a moment through
  `python3`, and says "not running" without Python.
- The keyring is asked over D-Bus by the app itself (`keyring.rs`), not by a helper with libsecret. It
  comes enciphered as libsecret asks for it, and plain only from a keyring that knows nothing else.
- A keyring that refuses to hand the password out (`GetSecret`) ends the import. Upstream's helper takes that for
  no password, and goes on with the cookies that need none.
- They hand on one of upstream's reasons and never the error of a library, which could name a
  file.

**Writing** (`client/src/browser_import/writable.rs`, `Engine::import`). Upstream hands every cookie to Electron,
and Chromium decides. WebKit does not decide the same: a Mac takes and sends cookies that no browser would, and
libsoup drops one for a whole public suffix without a word, so `tabs.c` asks it first. So our code decides, the same on both systems: prefixes, `Secure`, sizes,
sites that are a number, an expiry of at most 400 days. A cookie that does not say its SameSite is written as Lax.

- On a Mac: `WKHTTPCookieStore` of the profile's store, then a private method that writes it to the disk, if WebKit
  has it (`vendor/wry/src/wkwebview/tab.rs`). Without that call an import is lost when the app ends soon after.
  The store stays until the app ends, as one with a tab does: cookies without an expiry are only in it.
- On Linux: orders to the profile's program over its socket (`web-linux/tabs.c`), which answers once all are stored.
- A new profile is listed only after its cookies are in. If anything fails before that, what was written is cleared.
  An app that is ended between the two leaves them in a profile that no list has, as upstream's does.
- Nothing is offered where tabs do not run on this computer, before macOS 14 (profiles are not kept there), or with
  the switch for tabs on this computer off. The menu says which.
- The target is the server on this computer only, as upstream's primary environment.

**What starts it.** Everything that lists browsers or imports takes a `Press`, which only
`browser_import_view.rs` can make. No agent tool, server message, page or `TALIA_APP_TRIAL` leads there; a test in
`tests/it/browser_import.rs` holds the ways around that shut. Scenes and tests have no `Computer` or a made-up one. A release
also takes options for pictures and scripts and `RUNE_INSPECT_SOCKET`, by which a program can press the buttons: such
a start has no `Computer` either (`Start::is_by_hand`). What the system itself lets a program press stays open: on a Mac
after the person allowed it to control the computer, on Linux without a question (AT-SPI, a display of its own).

**Tried on a Mac** by `scripts/mac-run` (`import_cookies`): a made-up Helium and Keychain item, real presses, the page
signed in, and again after the app was killed right after the import; then a new profile with a cookie that has no
expiry, and a tab in it. The buttons are found by their names for a screen reader and pressed with the pointer, from
outside of the app, as it is released and started: no option and no socket. macOS asks whether talia may have the
password; the trial answers "Deny", which writes nothing, and then "Always Allow", after which it is not asked again.
If macOS takes no made-up answer there, `security` writes down the permission, and `summary.txt` says so. Not tried:
Full Disk Access for Safari.
