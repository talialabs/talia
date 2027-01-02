# The versions of the Mac app, out of GitHub alone

Every two hours `.github/workflows/version.yml` makes the newest commit of `main` a version, 0.2.N (0.1.0-rehearsal.N before that): it asks whether there is
one now, builds and tries it, has it signed and notarized, and publishes it. The app reads GitHub's releases by
itself (`releases.rs`, `updater/fetch.rs`), so its arrow is there soon after. No person, no agent and no other machine has a part in it.

- **The name.** `native/scripts/cut/version` names the line, and a person changes it: `0.2` makes 0.2.0, 0.2.1 and so on, `0.3.0-beta` makes
  0.3.0-beta.0, 0.3.0-beta.1. Names order as SemVer has it, 0.2.10 after 0.2.9 and every 0.1.0-rehearsal.N before 0.2.0; what is no such name (0.2, 00.2.1,
  0.2.1.4) is refused. One with a word is a pre-release on GitHub. One without is none, and "Latest" when it is the highest: `sign.yml` says so each time,
  else GitHub would go by the date.
- **On and off**: the repository variable `VERSIONS`; only `on` is on. A run that has begun goes on: cancel it too, and one of `sign.yml`. By hand: `gh workflow run version.yml`, the same questions.
- **Whether there is a version now** is decided by `native/scripts/cut/decide`; its head has the questions. `decide-test` tries every no.
- **Tests do not stop a version** (the user, December 25). All of them run every four hours beside the versions (docs/ci.md), and what is red is
  repaired beside them. So a version can hold a known fault. What a version has to pass: it compiles, the package opens on a Mac, connects and
  shows a thread, and the app takes the next update. Until then a red complete run stopped them, and a dangerous test that was red
  first and green later did too (`refs/looked`, no longer read).
- **The clock** is `clock.yml`: every push to `main` and four times an hour it starts `version.yml` when the last one began two hours ago and has ended. GitHub's
  own clock alone kept one time of eight on December 24 and 25. What was merged last before a quiet hour waits until GitHub's clock comes by.
- **Something went wrong**: a red run, and the clock that starts the next one is red too, for which GitHub writes to whoever pushed or changed
  the clock last (nobody gets a mail about a run that a run started). No version because of something that a person
  has to do is red too, once a day for the same words; every other no is green with one line why.
- **A version that is no good**: delete the release (`gh release delete v<version>`); leave `refs/published/<version>`, else its number
  comes again. The next commit that changes the app makes the next one.
- A package that was not signed (Apple was away, a trial was due) is asked for again each time, three signings at most.

## What a version goes on from

`native/scripts/cut/plan` finds the last good version on GitHub: a run of `version.yml` on `main` whose job `app` passed. From it come what is
new (the commits of the app and the server since), the build folder and the server. It goes on only from a commit that could have been signed: in its own history,
and once the head of `main`. Else a commit with a changed workflow, taken back before its merge, could leave a server in a version that is
signed. A trial (`version-try/**`) goes on only from trials of its own branch, and nothing goes on from a trial. (`plan-test`.)

The number is one more than the highest of the line that was given out or built, and the first of a line is 0. What the last version is, is asked
of all lines, so the first of a new one has what is new since the last of the one before. No number comes twice, also when its run failed: `ask` leaves an artifact
`version-<version>` in its run, and a number that has one is passed over. It is kept for 90 days, longer than a failed run can matter.

- **The server inside** is the last one's while `server-key` gives the same hash for both commits: all of `crates/`, the installer that
  it carries (`scripts/install`), the lock file, the toolchain and cargo's settings, without the Rust files in `crates/<name>/tests` (they count when a source names one; `server-key-test`).
  Else the job `server` builds it on a Mac of its own, beside `app`, which builds the app and then waits for it (`cut/await`). The trial of
  the update takes the same server, so nobody builds a second one.
- **Build folders** (`cut/warm`) go from version to version as artifacts, one for the app (`warm`) and one for each server (`warm-server`,
  `warm-linux-x64`, `warm-linux-arm64`): the repository's 10 GB of caches are full. A server says in its file `warm` which run left the folder it
  was built in; the versions between two builds leave none. Cargo goes by the time of a file, so files that are the same as then get an old
  time. Only what the last build used is packed: cargo deletes nothing, and the app's folder grew from 5.1 to 7.6 GB within a day. (`warm-test`.)
- **`cut/fetch`** takes an artifact in eight pieces at once and compares it with GitHub's sum: 7.6 GB in 65 s. In one piece it took between
  55 s and five minutes.
- **The server's release build has no `lto`** (December 26). With `lto = "thin"` every version went through all 630 crates again at the end, and
  `CARGO_INCREMENTAL` is not possible. Three commits one after the other in one folder on GitHub's arm64 Linux, seconds: from nothing, after a
  change in crates that many others use, after a change in one.

  | lto, codegen-units, incremental | nothing | wide | one | program, MB | memory at rest, MB |
  |---|---|---|---|---|---|
  | thin, 1, no (until then) | 1532 | 1226 | 583 | 281 | 148 |
  | none, 1, no | 1343 | 960 | 133 | 274 | 144 |
  | none, 16, yes | 1544 | 316 | 195 | 397 | 170 |
  | **none, 1, yes, no line tables** | 875 | 193 | 79 | 274 | not measured |

  Speed with a home of 930 MB (`tests/web/large`, eight rounds each): start, thread list, long thread and search are the same within the
  noise for all of them. A large page is drawn in 188 to 190 ms of processor time instead of 185 to 188. Line tables were never in what is given out.

  Going on from the build before does not help when a crate that nearly all others use has changed (December 27). One more field in a type
  of `talia-contracts` makes the compiler write the program of the 90 crates above it again: 35 and 37 minutes on GitHub's Mac, where one from
  nothing took between 27 and 41. (After some changes, a line more in a source or one in `talia-store`, each piece came out the same byte for
  byte, and it had still been made again.) It is neither the name under which it keeps its notes (one more library in a low crate changes that;
  with a name that stays the time was the same) nor the codegen-units (16 and 256: the same, and a larger program). So the work had to
  become less.
- **Our own crates of the server are built with `opt-level = "s"`, those of others with 3** (December 27). Below 2 and with `"s"` the compiler shares
  generic code, such as the reading and writing of JSON for a type: it is written once, with 3 again in every crate that uses it. (Sharing
  alone, at 3, brought most of it: 492 s.) What our crates use of other people's generic code is `"s"` with them. GitHub's arm64 Linux, slower sort
  of machine, seconds; "wide" is a step of `main` that changed `talia-contracts`:

  | ours at | nothing | wide | program, MB | memory at rest, MB | four agents write at once: processor time, s |
  |---|---|---|---|---|---|
  | 3 (until then) | 1352 | 1044 | 279 | 147 | 1.65 |
  | 1 | 760 | 440 | 248 | 141 | 1.72 |
  | **"s"** | 775 | 432 | 243 | 131 | 1.74 |
  | "s", nine crates of the database and the threads at 3 | 872 | 538 | 277 | 134 | 1.70 |

  What a person waits for (`tests/web/large`, ten rounds each: start, thread list, long thread, scrolling, sending, search) takes the same time within
  the noise, and an import too. The server's processor time is up to a tenth higher in some steps, by 10 to 30 ms. Ranking 10,000 threads for
  the palette took 57 ms instead of 46 for nine searches (x86-64). A page is drawn as before: other people's crates and `native/crates/page` do that.
  GitHub's Mac, once, seconds: from nothing 1132 (1630 to 2460 at 3), the same wide step 849 (2116), a small one 110.
  `package."*"` also builds build scripts and macros at 3; that costs little.
- **A folder that cannot be kept or unpacked costs time and nothing else.** On December 26 the app's had filled the Mac's disk, and a finished
  version was red for it.
- VERSION beside the app and Info.plist, which is under the signature, say the whole commit of the app and of its server (`talia`, `server`;
  `TaliaCommit`, `TaliaServerCommit`). NEW is one line for the person.
- The commit a run started by hand says it is of (`head_sha`) is the head of the branch, not one that it was told to check out. So a version is
  always built of the head.

Until December 25 the versions were cut by a machine of the owner's (`cut.yml`, `good-cut`, a signer for a Mac, never installed). They are in
the history, up to the commit before they were taken away.

## The servers of a version

A machine with Linux is updated to the version that the app has, so each version has `talia-linux-x64.tar.gz` and `talia-linux-arm64.tar.gz`
too: `servers.yml` (also a part of `release.yml`) builds them beside the Mac app, from the same commit and with the same number, which `ask`
gives out once for all. They cost no waiting: the program is that of the version before while its sources are the same (`kept-program`: the
key of the server inside the Mac app, and what links it), and else it is built in the folder of the last one that was.

- **`sign` does not wait for them.** A version for the Mac comes out also when one fails, hangs or waits for a machine to build on; one that
  fails makes the run red. T3 Code publishes nothing when one file is missing; here the app may not wait for a server. Machines stay at the
  version before until the next one, or until "Re-run failed jobs": `sign` is not run again then, and `add` has its answer of the first time.
  The next version does wait for the whole run (clock.yml), so for a server that hangs until its job's time is up.
- **`add`** puts them into the release once `sign.yml` has published it and both have ended (`cut/linux servers <run>`), so for about a minute it
  has the Mac's files alone, and for longer when the servers take longer than the app. All at once would need another `publish` job in `sign.yml` on the locked branch. A server that looks in that minute says that
  its file is not there and looks again (talia-service.md, "An update by a press": the files are in what it remembers of a release).
- Not signed, as every download for Linux: `SHA256SUMS` and GitHub's own digests are what a server checks.

## The Linux app of a version

`linux.yml` adds `talia-desktop-linux-x64.tar.gz` to the newest version, some time after the Mac's files: `version.yml` starts it when a version
is out and has its servers, and does not wait. It builds the same commit with the same version (`linux-app.yml`, also a part of `release.yml`) in the
build folder of the one before, puts the server beside it that the version has already as a download (without one it builds it), opens it under
Xvfb, and `native/scripts/cut/linux` puts it into the release: the files that are there and their lines in SHA256SUMS stay as they are. It is not
signed, and has no part in `signing`. When the next version is out before a build began, that one gets it and the older one stays without.
So the newest release has no Linux app for that time: a page looks for the newest one that has it. Red: nothing for Linux this time, the
next version tries again; by hand `gh workflow run linux.yml --ref main`. `linux-test` tries it with a stand-in for GitHub.
Only one job at a time writes the list of sums (`files-of-a-version`).

## The page of a version

A release is published with one line (`plan`, `sign.yml`). `release-notes.yml` then writes its text anew with `scripts/release/page`: one
sentence with the most noticeable changes, the changes since the release before (New, Faster, Fixed; the rest folded), the downloads with
their sizes, and a few words about updating. It changes the text alone, of releases that have `refs/published/<version>`. `version.yml`
starts it when a version is out and when its servers are added, `linux.yml` when the Linux app is; each time it looks at the five newest
and writes those that say something else than they should, so a missed start is made good by the next. By hand, `-f which=all`.

- The app shows this text as "What's changed", 16 KB of it at most, and draws no HTML. So the sentence and the lists are Markdown, and the
  rest is HTML, which only the page shows. A blank line inside an HTML block would end it.
- Titles are text from outside. Markdown and HTML are escaped, and a zero-width space stops `@name`, `#1`, addresses and commit ids from
  becoming mentions and links.
- The commits are those of `refs/published`, not of the tag, which can stand on a later commit of `main`.
- The sentence is by rule: new before repaired before faster, the native app first.
- A text that a person wrote stays on top, between `<!-- by hand -->` marks. An edit of a page that the script wrote is lost when it is
  written again.
- The picture is the site's, which shows the newest version: only the newest release has it.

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
`signing` refuse, and each refusal is one of a package's three signings.

**The order when the line changes** (`native/scripts/cut/version`): only after a version is out that was made with the scripts as they are,
and while no run of `version.yml` is going. Else the last of the old line and the first of the new one can have their tags on the same commit of
`main`, and so the same date in GitHub's list, of which a server takes the first.

**No release by hand while `Sign` runs** (`release.yml` with `publish=true`): what is "Latest" is decided before the signing and told to GitHub after it, so a
higher version that comes out between the two would lose the mark.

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
