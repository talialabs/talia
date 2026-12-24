# Quick versions of the Mac app

A merged fix of the native app as a signed version of its own, for a Mac that takes its updates from a
folder of signed versions. Releases (release.md) stay as they are; a quick version is never published.

- `.github/workflows/quick.yml`, started by a push to `ci-quick/**` of a commit that adds
  `.github/quick.json` (what is in it stands at the head of the workflow), so it needs nothing on `main`.
  Another workflow can call it with the same JSON as `ask`.
  - `app`, on a Mac: only the app is built. **The server inside** is taken out of a Release run, and only
    when `native/scripts/quick/server-key` gives the same hash for both commits: all of `crates/`, the lock
    file, the toolchain and cargo's settings, tests included (rather a server built once too often). The run
    has to be a Release run that passed, its zip has to match its SHA256SUMS and say the commit that was named.
  - `native/scripts/quick/warm` carries cargo's build folder from the last run to this one, as an artifact:
    the repository's 10 GB of caches are full. It holds the compiler's incremental state, so a fix compiles
    what it changed. Cargo goes by the time of a file, so files that are the same as then get an old time.
  - `native/scripts/quick/assemble` makes the zip as a release has it. VERSION beside the app and Info.plist,
    which is under the signature, say the commit of the app and that of its server (`talia`, `server`;
    `TaliaCommit`, `TaliaServerCommit`).
  - `native/scripts/quick/trial`: the packaged app opens as with a double click, connects to a server with
    the invented threads of `native/looks`, shows a thread in a window and goes on running. All scenes, both
    looks and the measuring stay with `mac-run`.
  - `clippy` and `tests` run beside it. What else the complete run holds goes on behind a version that is out.
- `native/scripts/quick/careful` lists what a quick version must not carry before a second reader and a green
  complete run: the updater, approvals and questions, sending and stopping, deleting, sign-in. By the names of
  files and, in all other files, by words of the changed lines. `--list` prints the files. It cannot see a
  change elsewhere that lets a press through to such a button.
- `native/scripts/sign-mac --quick <commit> <run> …` signs such a run's app; it refuses any other run, and an
  app of another commit. The notary stays: Apple enforces it on quarantined software only (WWDC 2019, session
  701), which an update that an app fetches itself is not, but leaving it out would save about three minutes
  that overlap with the next build, for a weaker check in the updater.
- `native/scripts/quick/sign-requests`, on the Mac with the key and in its owner's session: signs what was
  asked for in `<folder>/.quick/requests` and calls `put-version`. An older version is not put beside a newer.
- `native/scripts/quick/mac-helper`: a LaunchAgent that runs that by itself. Set up by the owner or not at all.

**Numbers:** a version is `<last release>.<n>`: after that release, before the next. A version whose complete
run turned red gets a file `withdrawn` (one line: why) in its folder.

**A server change** needs a Release run first; its number is then the one the quick versions count from.
