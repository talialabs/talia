# The hourly cut: versions of the Mac app from `next`

Every hour the newest commit of `next` whose complete run is green becomes the next version,
0.1.0-rehearsal.N, in the folder a Mac takes its updates from. Nothing new or nothing green: no version. A
cut is never published; releases (release.md) stay as they are. The clock itself, `cut`, is a tool of the
coordinator's machine and not in this repository.

- `.github/workflows/cut.yml` runs on a push of **the bare commit** to the branch `cut` (`cut-try/**` for a
  trial). Nothing is added to the commit and nothing is passed in, so the workflow and the scripts that made
  a version are the ones that were merged. `native/scripts/cut/plan` finds the last good cut on GitHub and
  takes from it the number, what is new (the commits of the app and the server since), the build folder and
  the server. It goes on only from a cut whose commit is in its own history: a commit pushed to `cut` past `next`
  may bring a changed workflow, and what it leaves must not get into a version that is signed. (`plan-test`.)
  `first` holds the first number; if the history of `next` were ever rewritten, it has to be raised.
  - Job `app`: builds the app, packs it (`assemble`) and tries the package (`trial`): opened as with a double
    click, it connects to the server inside it and shows a thread. A cut is good when this passed.
  - Job `long`, beside the signing: `mac-run` and the measuring. Red is told and takes nothing back.
- **The server inside** is taken from the last cut while `server-key` gives the same hash for both commits: all
  of `crates/`, the lock file, the toolchain and cargo's settings, tests included (rather built once too
  often). Else it is built in the same job, which then takes about 25 minutes longer.
- **`warm`** carries cargo's build folder from cut to cut, as an artifact: the repository's 10 GB of caches are
  full. It holds the compiler's incremental state. Cargo goes by the time of a file, so files that are the
  same as then get an old time.
- VERSION beside the app and Info.plist, which is under the signature, say the whole commit of the app and of
  its server (`talia`, `server`; `TaliaCommit`, `TaliaServerCommit`). NEW is one line for the person.

## The signer (`native/scripts/cut/signer/`)

A program of macOS on the Mac with the key, installed by the owner's own hand (`install`, taken away by
`remove`). It runs as a hidden user `_taliasign` whose keychain holds a copy of the key; its files belong to
root, and it does not run when they do not. Whoever wants something signed puts the package of a run into
`/var/db/talia-signer/in/<run>.zip`. The number is all it takes from them; the rest it asks GitHub without any
sign-in: a cut of our repository whose job `app` passed; its commit in `rewrite` now; the complete run of exactly
that commit green (`task.yml`, a push to `rewrite`, the job `result`); the sum of the file; newer, by number and
by commit, than what was signed last. No answer: no signature. The notary stays: Apple asks for it on
quarantined software only (WWDC 2019, session 701), which an update that an app fetches itself is not, but
leaving it out would save three minutes for a weaker check in the updater.

Apple's `notarytool` and `stapler` are taken from the Command Line Tools: an administrator can move Xcode away and
put another there without a password; those belong to root.

What it does not protect from: whoever can put code on `rewrite` with a green complete run gets it signed,
because the workflows that say "green" are in that code too. And as long as the key is in the owner's login
keychain as well, programs of the owner can use it there without the signer.

## Tried and not tried

- `signer/sign-test`: every refusal, with stand-ins, on Linux and on a Mac. `signer/trial`, by `signer.yml` on
  GitHub's Mac: installed, started by launchd, refusing and signing with a certificate made there, removed.
- Not tried: the owner's key, Apple's check from the hidden user, macOS 27.
- Times on GitHub's 3-core Mac: the app alone 948 s from nothing; with a build
  folder 95 s for a small fix, 210 s for a middle one, 390 s for one of 213 files, and 780 to 844 s for a commit
  that switched on a feature of Rune, all of which is then compiled again. Around the build: 2 to 3 minutes to
  fetch and unpack the folder, 1 to pack it, 1 to make and try the package.

## What surprised

- Fetching and unpacking the 1.8 GB of the build folder took 46, 111 and 179 s: GitHub's Macs differ that much.
- macOS takes a self-made certificate for signing only without the extensions that OpenSSL adds by itself.
- The commit a Release run says it is of (`head_sha`) is not always the one it built: it checks out what it was
  told to. That is why a cut is the bare commit.
