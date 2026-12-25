# The versions of the Mac app, out of GitHub alone

Every two hours `.github/workflows/version.yml` makes the newest commit of `main` a version, 0.1.0-rehearsal.N: it asks whether there is
one now, builds and tries it, has it signed and notarized, and publishes it as a pre-release. The app reads GitHub's releases by
itself (`releases.rs`, `updater/fetch.rs`), so its arrow is there soon after. No person, no agent and no other machine has a part in it.

- **On and off**: the repository variable `VERSIONS`; only `on` is on. A run that has begun goes on: cancel it too, and one of `sign.yml`. By hand: `gh workflow run version.yml`, the same questions.
- **Whether there is a version now** is decided by `native/scripts/cut/decide`; its head has the questions. `decide-test` tries every no.
- **Tests do not stop a version** (the user, December 25). All of them run every four hours beside the versions (docs/ci.md), and what is red is
  repaired beside them. So a version can hold a known fault. What a version has to pass: it compiles, the package opens on a Mac, connects and
  shows a thread, and the app takes the next update. Until then a red complete run stopped them, and a dangerous test that was red
  first and green later did too (`refs/looked`, no longer read).
- **Something went wrong**: a red run, and GitHub writes to whoever changed the clock last. No version because of something that a person
  has to do is red too, once a day for the same words; every other no is green with one line why.
- **A version that is no good**: delete the release (`gh release delete v<version>`); leave `refs/published/<version>`, else its number
  comes again. The next commit that changes the app makes the next one.
- A package that was not signed (Apple was away, a trial was due) is asked for again each time, three signings at most.

## The Linux app of a version

`linux.yml` adds `talia-desktop-linux-x64.tar.gz` to the newest version, an hour after the Mac's files: `version.yml` starts it when a version
is out and does not wait. It builds the same commit with the same version (`linux-app.yml`, also a part of `release.yml`), opens it under
Xvfb, and `native/scripts/cut/linux` puts it into the release: the Mac's files and their lines in SHA256SUMS stay as they are. It is not
signed, and has no part in `signing`. When the next version is out before a build began, that one gets it and the older one stays without.
So the newest release has no Linux file for an hour: a page looks for the newest one that has it. Red: nothing for Linux this time, the
next version tries again; by hand `gh workflow run linux.yml --ref main`. `linux-test` tries it with a stand-in for GitHub.

## The key

`sign.yml` signs. Its key is a lent Developer ID, so a leak would hurt somebody else.

- The secrets lie in the environment `release`: SIGNING_KEY, SIGNING_CERTIFICATE, NOTARY_KEY, NOTARY_KEY_ID, NOTARY_ISSUER. It is open to **the
  branch `signing` alone**, also for administrators. A ruleset lets nobody make that branch, push to it, delete it or set it back.
- `version.yml` starts `sign.yml` as it stands on `signing`, by hand of the run's own token. So nothing that lands on `main` comes near the key.
- `sign.yml` asks the questions again on that branch, takes the package by
  GitHub's own sum of it, packs it anew with plain files and folders only, runs in one attempt and never a second, and gives secrets to two steps only
  (`native/scripts/cut/signing key` and `notarize`). The keychain is deleted before Apple is asked. The app is started for the first time in
  another job without the key.
- `native/scripts/cut/release-key` puts them there, run by the owner on their Mac: `reuse` takes the identity that signs already, exported by hand
  in Keychain Access (the owner's choice, December 25), and Apple's key for the notary; `request` and `store` make a new one. `release-key-trial` tries both
  on GitHub's Mac (a push to `signing-try/<name>`).

**The order when the questions change**: land it on `main`, move `signing`, and only then switch the versions on. Else the old questions on
`signing` refuse, and each refusal is one of a package's three signings. The older way (`cut.yml`, `bin/cut`) has to rest by then: it does not
see a number of `version.yml` that is not published yet.

**Moving `signing` along** is needed when something changed that counts there: `sign.yml`, `native/scripts/cut/{decide,signing,apple}`,
`native/scripts/{check-version,mac-app.entitlements}`, `scripts/release/{mac-dmg,check-private}`, TEAM in `store.rs`, and
`update-trial-paths` is read of the commit that is signed. Only with the owner's yes and after a review of
`git diff origin/signing <commit of main>`: switch the ruleset "signing: locked" off, push the commit, switch it on again.

**What it does not protect from**: whoever can push to `main` gets their code signed, after the questions above. Whoever administers the
repository can take the locks away on purpose; GitHub's audit log has that.

**Refs lead to a file, not to the commit** (`refs/published`): a run's own token may not make a ref to a commit whose workflows
differ from those of `main` now. Tried on Dec 24: refused for a ref, a tag object and a release, allowed for a file. For the same reason the
tag of a version stands on a later commit of `main` when a workflow changed meanwhile.

## Not tried

The Linux app on a real desktop: it was opened on a screen that is none. `signing-trial` (a push to `signing-try/**`) tries the signing with
a certificate made for it; with the real key and Apple's answer 0.1.0-rehearsal.24 went out first, on December 25.
