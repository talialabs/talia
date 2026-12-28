# Native app: cookies of another browser

Upstream: `apps/desktop/src/preview/BrowserImport`, `docs/user/browser-import.md`. Ours:
`native/crates/client/src/browser_import.rs` and its folder. The parts for Windows are left out.

**Reading** (`list`, `read`). `tests/upstream/browser_import.mjs` runs upstream's whole importer on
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
- `list` and `read` hand on one of upstream's reasons and never the error of a library, which could name a
  file.
