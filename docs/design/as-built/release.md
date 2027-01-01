# The downloads

`.github/workflows/release.yml` makes a version, started by hand:

    gh workflow run release.yml --ref main -f version=0.3.0-beta.1 -f commit=<sha> -f publish=false

With `publish=false` the downloads are artifacts of the run; with `publish=true` they become the
release `v<version>`, and a version that exists is refused. A name with a word in it is a pre-release, one
without is none (versions.md, "The name"). `only=` names some of the downloads,
for a try: a release holds all six. Afterwards `scripts/release-links <version>` prints the list for
the public page. Nothing is built on a developer's machine: a program built there holds its paths and
user name.

**Publishing goes by `--ref main`.** The publishing job runs in the environment `publish`, which is
for `main` only, and the run refuses at its start: a commit that is not in `main` (also for a run on
`main` that does not publish: GitHub finds a fork's commit by its SHA, and the build would run it), or
one whose `.github/workflows` are not `main`'s, which the run's token may not tag.

## What exists

| Download | Built on | Tried in the workflow |
| --- | --- | --- |
| `talia-linux-x64.tar.gz`, `talia-linux-arm64.tar.gz` | ubuntu-22.04 (glibc 2.35) | `scripts/release/smoke.mjs` |
| `talia-macos-arm64.tar.gz` | macos-15 | the same |
| `talia-mac-app-arm64.zip` | macos-15 | drawn and started, also with the hardened runtime |
| `talia-mac-app-arm64.dmg` | macos-15 | opened, and its app compared with the zip's |
| `talia-desktop-linux-x64.tar.gz` | ubuntu-22.04 | its window opens under Xvfb, and the server beside it is started and answers |

The server's are `scripts/package.sh`'s folder, with upstream's web app as `ci.yml` builds it, once
for all of them. `smoke.mjs` unpacks the archive, starts talia with a temporary HOME and the scripted
`claude` of parity, asks for the page, a script of it and `/.well-known/t3/environment`, gives the
agent one message and stops the server. Each download holds talia's licence, upstream's, a README
(`scripts/release/README-*.md`) and THIRD-PARTY.txt (`scripts/release/third-party`: `cargo metadata`
and the crates' licence files, also of crates kept in a workspace's `vendor`; the licences of
Playwright's page engine and of the workflow host's bundle; for the web app, upstream's own
`third-party-licenses.json`).
A server's download also holds `scripts/install`, so that it installs itself: `scripts/install .`.
`check-private` refuses a path below `/home` or `/Users` that is not the runner's, and what looks like
a key or token; given words as well, on a developer's machine, it refuses those too. SHA256SUMS goes with them, and published files that this workflow built have GitHub's
build attestation.

The Linux app's download holds `talia` beside `talia-desktop` (without `web/`, by which the app's update tells it from a server's own
download), and the licences of what that compiles in as `THIRD-PARTY-server.txt`. The two are updated together (native.md, "The app
updates itself"): an archive without `talia` is refused by an app that has one, so `assemble linux-app` asks for the server.

The servers are built by `servers.yml`, which `version.yml` calls too: every version of the Mac app has those for Linux (versions.md).

The Linux app is built by `linux-app.yml`, which `linux.yml` calls too, for each version of the app (versions.md).

A person first installs the Mac app from the `.dmg` (`scripts/release/mac-dmg`: talia.app beside a link to Applications,
as upstream's, without its picture and layout). The `.zip` is what the app's own update fetches. Every image is opened
again and refused when it holds anything but that app, the papers of the folder it was made from and the link, names with
"." included (but `.fseventsd`, which macOS may leave), or a private path (`mac-dmg --check`, which the publishing job asks of a signed one too;
there the app of the folder may have one file more, the ticket of Apple's notary service).

**Signing the Mac app** is done by hand on the Mac that holds the key, never by GitHub. Once:
`gh variable set APPLE_TEAM_ID` (the Team ID of the Developer ID), the same in `TEAM` of
`native/crates/client/src/store.rs`, and a keychain profile for notarytool (the head of `native/scripts/sign-mac` says
how). `scripts/release/mac-team` compares the two before the app is built, before it is signed and before a signed one is
published: no Mac could update an app that names another team or none.

1. A dry run on `main` for the version and commit, and its run id.
2. `native/scripts/sign-mac <run id> "Developer ID Application: …"`: it takes only a run of this
   workflow that was started by hand on this repository's `main`, fetches the zip and its sum from it,
   compares them, signs (with the microphone as the only entitlement, `mac-app.entitlements`), makes the `.dmg` from the
   signed app and signs that too. All of it then stands in `signed/run-<run id>` and stays there. The `.dmg` is
   submitted to Apple, once: that makes a ticket for the app in it as well. With the tickets stapled to both, the
   `.zip` is written beside it.
   Apple can take hours. The script asks every 30 seconds for `--wait` minutes (60) and goes on after network errors;
   it ends with 3 when Apple refused (and shows its log) and with 4 when nothing is decided yet. `sign-mac --resume <folder>`
   goes on from there, without signing or submitting again. `--no-notarize` ends with the signed app and `.dmg`, for a
   Mac of one's own; they cannot be published, and `--resume` has them notarized later.
3. Attach both files to a draft release `v<version>` (`sign-mac` prints the command).
4. Run the workflow on `main` with `publish=true` for the same version and commit. It checks that the
   zip is of that version and commit, has talia's bundle id, is signed by that team with the hardened
   runtime, notarized and stapled, that the `.dmg` is notarized and holds the same app, publishes both in place of its own, and the notes say that it is
   signed. The log does not print the signer's name.

## One line for a new computer

`scripts/get` (POSIX sh) is fetched from `main` and piped into `sh`. It takes the release by the rule of `talia update` (talia-service.md, "An update from
GitHub"), with `--version` for one by its name, and repeats that rule and those checks in sh and python:
`curl` with https alone (`--proto` and `--proto-redir`), SHA256SUMS and GitHub's digest, an archive of
files and folders below `talia-<platform>/` only, `release <version>` in VERSION. Then it runs the
package's `scripts/install`, and `talia install` for the command: what is in that one's way is said and is
no failure, and its words name `talia` only when that starts the new one. It works in `~/.talia-get.XXXXXX` (mode 0700), which goes when the script
ends and on HUP, INT, QUIT, PIPE and TERM, not after `kill -9` or a loss of power. A terminal that closes
while the installer copies can leave `talia-apps/.<commit>.installing`, which the next install removes.
Before curl 8.4, `--max-filesize` does not count for an answer that does not say its length; the digests
still decide what is unpacked. Its only tie to this repository that can break: the names of the files and the platforms,
and `talialabs/talia`.

It reads no variable of its own, for tests either. `crates/talia-server/tests/it/get.rs` runs the script
as it is, over real https: the `curl` on the test's `PATH` adds a certificate made for the test and
sends GitHub's names to a server on this machine (`get_server.py`). Not tried: a Mac (the macos workflow
would run these tests), a real full disk. From GitHub it was tried once on Linux, with a pre-release and an
empty home, before it made the command.

Where it differs from `talia update`:

- No token, so it cannot fetch from a repository that is not public.
- It never installs over a talia that is there.
- `--version` with a preview installs it after saying so; `talia update` asks, also with `--yes`.
- A download that breaks off is not tried again or gone on with.
- It does not look whether the program is for this computer before installing; `scripts/install` runs it
  before it switches to it.
- python reads the archive and then the system's `tar` unpacks it, where `talia update` hashes and
  unpacks through one open file. The folder is the person's alone.

**A service built from source before the downloads held `scripts/`** cannot go back by itself from one
that does not start: the installer that is compiled into it takes `scripts` for somebody's and refuses, so
the new version stays installed and the service stopped. The way out is
`~/.local/share/talia-apps/<new>/scripts/install ~/.local/share/talia-apps/<old>` and `service restart`.

## Updating a downloaded talia

The native app is built with `TALIA_RELEASE_VERSION` set to the release's version
(`option_env!`), since an installed copy has no VERSION file beside it. A version with a word in
its name is a pre-release, which `releases/latest` does not name: whoever looks for a newer one lists
`api.github.com/repos/talialabs/talia/releases` and leaves out drafts.

`talia update` (talia-service, `fetch.rs`) depends on this: the tag `v<version>`, the files
`talia-<platform>.tar.gz` with the one folder `talia-<platform>`, `SHA256SUMS`, and the line
`release <version>` in `VERSION`. A new file beside them in a server's folder has to be added to `PARTS`
in talia-service's `command.rs` and in `scripts/install`, or `talia uninstall` leaves that version.

The native app updates itself (native.md, "The app updates itself"). It depends on the same: the tag, its download's name
and one folder, one line for it in `SHA256SUMS`, and `release <version>` in `VERSION`; on a Mac on the signature by the
team in `TEAM` of `native/crates/client/src/store.rs`, which has to be the one of `APPLE_TEAM_ID`, and on
`CFBundleShortVersionString`. A renamed file or folder cuts off every copy that is out there.

A server that runs as the service fetches a newer version ahead and installs it by a press in the app or the web app
(talia-service.md, "An update by a press"). One that was started by hand refuses: a person runs `talia update`.
talia-maintenance's updates are of the agents' CLIs. A copy of the native app that
cannot replace itself says that there is a newer one and opens its page. `talia --version` prints the release from the VERSION file.

## What is missing

- No download for Intel Macs, Windows, or a Linux desktop on arm64.
- The version is not built into the programs: the server still names upstream's server version to
  the web app, and only VERSION says the release.
- `publish=true` has not been run: the attestation, the release itself and the signed zip's way are
  untried. `TEAM` names the team that signs since Dec 23. `sign-mac` has signed on a Mac, but not come to its end there:
  Apple had not decided after an hour. What follows the decision was tried with stand-ins (`native/scripts/sign-mac-test`).
- The app inside the signed `.dmg` has no ticket of its own (the one of the `.zip` has): a ticket exists only after the image
  is submitted. Gatekeeper is said to take
  the image's own for it, which Apple's page does not say: the first start on a Mac without network is not tried. The app asks Gatekeeper about itself as it
  starts (`updater/signature.rs`), so without network a copy from the image may turn its updates off until the next start.
- The Mac app's icon is `assets/icon.svg`: `native/scripts/mac-icon` draws the pictures (kept in
  `native/icon/talia.iconset`), and `mac-app` makes `talia.icns` of them with `iconutil`. That step has not run on a Mac yet.
- `mac-dmg` has not run on a Mac: it was tried with stand-ins for `hdiutil` and `codesign`. The check lets one name of
  macOS's own pass in the image, `.fseventsd`; any other makes the first dry run fail.

## What surprised

- A workflow that is not on the default branch can be started by hand only after GitHub has run it
  once.
- Upstream's build puts `third-party-licenses.json` into the web app.
- Upstream's web app holds a list of common passwords, which a scan of a package for a person's
  name or a machine's can hit (`ElectronManagedAuthShell-*.js`). `check-private` leaves the words out
  for exactly that file, known by the SHA-256 of what it holds without the build's hashes in its
  imports.
- The server built on ubuntu-22.04 needs only glibc 2.34, so it also runs on RHEL 9. Two functions of 2.35 came in with the
  drawing of pages (`hypot`, `hypotf`); `scripts/package.sh` links their first version instead
  (`scripts/release/old-glibc.c`), which every glibc has.
