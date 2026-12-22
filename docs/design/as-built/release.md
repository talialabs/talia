# The downloads

`.github/workflows/release.yml` makes a version, started by hand:

    gh workflow run release.yml --ref main -f version=0.1.0 -f commit=<sha> -f publish=false

With `publish=false` the downloads are artifacts of the run; with `publish=true` they become the
pre-release `v<version>`, and a version that exists is refused. `only=` names some of the downloads.
Afterwards `scripts/release-links <version>` prints the list for the public page. Nothing is built on a
developer's machine: a program built there holds its paths and user name.

## What exists

| Download | Built on | Tried in the workflow |
| --- | --- | --- |
| `talia-linux-x64.tar.gz`, `talia-linux-arm64.tar.gz` | ubuntu-22.04 (glibc 2.35) | `scripts/release/smoke.mjs` |
| `talia-macos-arm64.tar.gz` | macos-15 | the same |
| `talia-mac-app-arm64.zip` | macos-15 | drawn and started, also with the hardened runtime |
| `talia-desktop-linux-x64.tar.gz` | ubuntu-22.04 | its window opens under Xvfb |

The server's are `scripts/package.sh`'s folder, with upstream's web app as `ci.yml` builds it, once
for all of them. `smoke.mjs` unpacks the archive, starts talia with a temporary HOME and the scripted
`claude` of parity, asks for the page, a script of it and `/.well-known/t3/environment`, gives the
agent one message and stops the server. Each download holds talia's licence, upstream's, a README
(`scripts/release/README-*.md`) and THIRD-PARTY.txt (`scripts/release/third-party`: `cargo metadata`
and the crates' licence files; for the web app, upstream's own `third-party-licenses.json`).
`check-private` refuses a path below `/home` or `/Users` that is not the runner's, and what looks like
a key or token. SHA256SUMS goes with them, and published files that this workflow built have GitHub's
build attestation.

**Signing the Mac app** is done by hand on the Mac that holds the key, never by GitHub:

1. A dry run for the version and commit; download `talia-mac-app-arm64.zip` and unpack it.
2. `native/scripts/sign-mac talia-mac-app-arm64/talia.app "Developer ID Application: …"`.
3. Attach `signed/talia-mac-app-arm64.zip` to a draft release `v<version>` on GitHub.
4. Run the workflow with `publish=true` for the same version and commit. It checks that the zip is of
   that commit, signed with the hardened runtime, notarized and stapled, publishes it in place of its
   own, and the notes say that it is signed.

## Updating a downloaded talia

talia never replaces itself: `server.updateServer` refuses as a server started by hand does
(talia-host), and the web app offers no button. talia-maintenance's updates are of the agents' CLIs.
A person downloads the newer one and puts it in the old one's place; the README says so. `talia
--version` prints the release from the VERSION file.

## What is missing

- No download for Intel Macs, Windows, or a Linux desktop on arm64.
- The version is not built into the programs: the server still names upstream's server version to
  the web app, and only VERSION says the release.
- `publish=true` has not been run: the attestation, the release itself and the signed zip's way are
  untried. No Developer ID certificate exists yet, so `sign-mac` has never run.

## What surprised

- A workflow that is not on the default branch can be started by hand only after GitHub has run it
  once.
- Upstream's build puts `third-party-licenses.json` into the web app.
- Upstream's web app holds a list of common passwords, which a scan of a package for a person's
  name or a machine's can hit (`ElectronManagedAuthShell-*.js`): a false hit.
- The server built on ubuntu-22.04 needs only glibc 2.34, so it also runs on RHEL 9.
