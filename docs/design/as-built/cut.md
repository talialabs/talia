# The hourly cut: versions of the Mac app from `next`

**Going out of use**: versions.md is the way after it. This one is taken away when the first version of that one is in the app.

Every hour the newest merged commit of `next` becomes the next version, 0.1.0-rehearsal.N, in the folder a Mac takes its
updates from. The whole suite (`task.yml`) runs every four hours only, so a version may have passed no more than the
short trial of its package; while the last complete run is red there is none. A cut is never published; releases
(release.md) stay as they are. The clock itself, `cut`, is a tool of the coordinator's machine and not in this repository.

**The last complete run** is that of the newest pushed commit that has an answer, not the one that was started last: a
green one of an older commit, started again, does not cover a red one after it. Every push leaves an empty run
(everything skipped) and the clock starts the newest one again, as its second attempt. Passed over are: skipped,
cancelled, still at work. But from the third attempt on such a run stops everything, because it may hide a red one.
So when the newest were only cancelled, the last finished one counts, until what was pushed first after it is ten hours
old: then nothing is made or signed until there is an answer. A repair gets a version when its own complete run is green,
or the red one is, tried again.

**The line** is `rewrite` and becomes `main`. `cut`, `plan` and `good-cut` ask both as one list, by the time of the push:
the last answer is that of `rewrite` until `main` has a complete run of its own that ended, and from then on that of `main`,
green or red. The ten hours run on across the switch. A list that has all its hundred pushes may not be whole, so the other
one counts only as far back.

**"The app takes the next update"** is not in the short trial: a version takes only what is signed with the real key, so
it needs an app of its own (`mac-update-trial`, 11 minutes and two builds). Instead `cut` compares the commit with the
last one whose update-trial.yml was green, in all of `native/scripts/update-trial-paths` and in the Mac's build image,
and makes no version when one differs, when that trial is red, or older than 36 hours. That trial has to be of a commit of
the line and to build everything out of it. Only `cut` asks this, the signer does not. The trial does not run sign-mac,
mac-dmg, release.yml or the signer: a change there only makes it run once more.

- `.github/workflows/cut.yml` runs on a push of **the bare commit** to the branch `cut` (`cut-try/**` for a
  trial). Nothing is added to the commit and nothing is passed in, so the workflow and the scripts that made
  a version are the ones that were merged. `native/scripts/cut/plan` finds the last good cut on GitHub and
  takes from it what is new (the commits of the app and the server since), the build folder and
  the server. It goes on only from a cut that the signer would have taken: its commit is in
  its own history, was the head of the line once, and the first complete run of it or of what came after it is not
  red. Else a commit with a changed workflow, pushed to `cut` and taken back before the merge, could leave a server in a
  version that is signed, and what a red commit left would outlive its repair. A trial goes on
  only from trials of its own branch, and nothing goes on from a trial. (`plan-test`.)
  The number is one more than the highest there was: of the cuts before, and of what lies in the person's folder, also
  when it was made by hand. GitHub cannot see that folder, so `cut` keeps the highest of it as `refs/published/<version>`.
  - Job `app`: builds the app, packs it (`assemble`) and tries the package (`trial`): opened as with a double
    click, it connects to the server inside it and shows a thread. A cut is good when this passed.
  - Job `long`, beside the signing: `mac-run` and the measuring. Red is told and takes nothing back.
- **The server inside** is taken from the last cut while `server-key` gives the same hash for both commits: all
  of `crates/`, the lock file, the toolchain and cargo's settings, without the Rust files in `crates/<name>/tests`
  (they count when a source names one; `server-key-test`). Else it is built in the same job, which then takes
  about 40 minutes longer.
- **`warm`** carries cargo's build folder from cut to cut, as an artifact: the repository's 10 GB of caches are
  full. It holds the compiler's incremental state. Cargo goes by the time of a file, so files that are the
  same as then get an old time.
- VERSION beside the app and Info.plist, which is under the signature, say the whole commit of the app and of
  its server (`talia`, `server`; `TaliaCommit`, `TaliaServerCommit`). NEW is one line for the person.

## Signed by hand (`native/scripts/sign-mac`, `cut/good-cut`)

Until the signer below is installed, the owner's agent on the Mac with the key signs a cut with `sign-mac <run id>`, as it
does a Release run. `good-cut` first asks GitHub for everything the signer asks: a cut of our repository whose job `app` passed,
its commit in `main` and once the head of the line, the last complete run green and not too old, the sum of the package. Higher
than what was given out is asked of `refs/published`. No answer is a no.

It asks one thing more. A test of something dangerous (approvals, sending, stopping, deleting, updates, signing, sign-in, stored
data) that was red first and green later stops every version until a person has found out why. What was tried twice is known on
the machine of `cut` only. So `cut` puts a mark on the green complete run, `refs/looked/<run>-<attempt>` on its commit, when there is no
such test or a person's finding for each is written down; without it nothing is signed. The mark protects from forgetting, not
from somebody who may push to the repository.

This is weaker than the signer: the key is in the owner's keychain, and the script is that of the checkout. It has to be a
commit of `main`.

## The signer (`native/scripts/cut/signer/`)

A program of macOS on the Mac with the key, installed by the owner's own hand. It runs as a hidden user `_taliasign`
whose keychain holds a copy of the key; its files belong to root, and it does not run when they do not. Whoever wants
something signed puts the package of a run into `/var/db/talia-signer/in/<run>.zip`. The number is all it takes from
them; the rest it asks GitHub without any sign-in: a cut of our repository whose job `app` passed; its commit in `main`
now; that commit once the head of `rewrite`; the last complete run of `rewrite` green (`task.yml`, a push to it, the job
`result`) and the commit not older than the one that run was of; the sum of the file; newer, by number and by commit, than what was signed last. No answer:
no signature. The notary stays: Apple asks for it on quarantined software only (WWDC 2019, session 701), which an update
that an app fetches itself is not, but leaving it out would save three minutes for a weaker check in the updater.

Branches are asked for by their full name and compared by commit: git takes a tag before a branch of the same name.
Whether a commit was the head of `rewrite` is in GitHub's list of pushes (`/activity`), which needs no sign-in.

`command <commit>` prints the line that installs it: root fetches `install` into a folder of its own, compares its sum,
and `install` does the same with the other files (`sums` writes them into it). It does not start out of any folder
that others can write, nor where `sudo` asks for no password. `/Library/TaliaSigner/remove` takes all away.

Apple's `notarytool` and `stapler` are taken from the Command Line Tools: an administrator can move Xcode away and
put another there without a password; those belong to root.

What it does not protect from: whoever can put code on `rewrite` and `main` gets it signed, up to ten hours before any
complete run has seen it. The workflows that say "green" are in that code too. And as long as the key is in the owner's login
keychain as well, programs of the owner can use it there without the signer.

## Tried and not tried

- `good-cut-test`, `sign-mac-test`: every refusal, with stand-ins, on Linux and on GitHub's Mac (`signer.yml`).
- `signer/sign-test`: every refusal, with stand-ins, on Linux and on a Mac. `signer/trial`, by `signer.yml` on
  GitHub's Mac: installed, started by launchd, refusing and signing with a certificate made there, removed.
  Also broken off by Ctrl-C and by a wrong password, after which nothing of it is left.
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
