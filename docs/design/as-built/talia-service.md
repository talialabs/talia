# talia-service

`talia service install | status | restart | stop | uninstall | update`: the server as a service of the
user, with systemd or, on a Mac, with launchd; and `talia update`, which fetches a release. Upstream:
`cli/service.ts`, `cloud/bootService.ts`, `cli/update.ts`. How a person uses it: `docs/running.md`,
"As a service" and "Updating".

## What exists

- `unit.rs`: the unit file, written and read back. `ExecStart` is the only place where the options are;
  a unit that does not read back is left alone and named. Values are quoted for systemd (`%`, `$`, `"`,
  `\`), and a control character is refused, so that no value can add a line.
- `manager.rs`: what the commands need from either of the two, and what is the same for both.
- `launchd.rs`: every call of `launchctl`, always in `gui/<uid>`. See "On a Mac".
- `systemd.rs`: every call of `systemctl --user`, `loginctl show-user` and `journalctl --user`. Never
  `sudo`, never another unit.
- `server.rs`: the record `server-runtime.json`, the ownership lock, the last errors of the log, the
  program of a process.
- `lib.rs`: the commands and what they say.
- `up.rs`: `talia up` and `talia status` (upstream's `cli/up.ts`): whether other devices can reach the
  service. One way is `--lan` in the unit, and `up` installs again with that alone changed. The other is Talia
  Connect, behind the trait `Link` (`talia-server/src/connect.rs` has it from `talia-connect`): it is turned on and
  off without a restart. Every question comes before the sign-in, which reads the terminal by itself. `status
  --json` has upstream's keys, with `connect: null` as in its builds without T3 Connect. While a server
  runs, its own record says who can reach it, not the unit; a server started by hand is named.
- `talia service tailscale` is for the desktop app's switch alone and not in the help. Without `on` or `off` it says
  as JSON what stands in the way (`talia_tailscale::look`); with one it installs the same service again with
  `--tailscale-serve` alone changed. It is a command and no call of the server, so that no paired device can use it.
  The app runs its own program, and the service another one, maybe older and without the watch on Funnel. So `on`
  first asks the installed program for `service tailscale`, which came with that watch, and refuses with "Update the
  server first" where it does not know it; one that crashes or hangs "did not answer". The look says this too, and
  which lines of somebody's own the new unit file drops (`before_tailscale`). `off` is always possible.
- `ensure.rs`: a server in the background for `talia connect`. It installs the service with the usual options
  when there is none (on the next free port when 4773 is taken), and starts one that is down as it is: it never
  writes a unit that is there, whatever version or options that has, so it need not ask. `Failed` and `Stuck`
  differ by the unit file: with one for the same data nobody should be told to run another server.
- `protect.rs`: `talia service protect [--undo] [--yes]` (upstream's `cloud/serviceProtection.ts`): settings for
  the user's slice and manager as root, and for the service as the user, in files `90-talia-protect.conf`. Those
  of T3 Code have another name, and neither touches the other's. The files and the root script are compared with
  what upstream's code gives (`tests/upstream/protect.mjs`).
- `called.rs`: how a command that a text names is called here (upstream's `cli/invocation.ts`): `talia` when that
  starts this very talia, else the full path, with `--base-dir` when the data is elsewhere. Texts stay as `talia …` in
  the code; `Called::put` changes what is between the backquotes when they are printed (`talia-server/src/hints.rs`
  does it for `connect`, `tunnel`, `pair`, `auth` and the like, and for the "Fix:" of a check). So never write a
  command for *another* machine between backquotes in such a text. The app's own texts do not go through it.
- `command.rs`: `talia install` (a script `~/.local/bin/talia`) and `talia uninstall` (service, command, versions;
  never the data). A version is removed only when nothing but the parts of a package is in it and no database
  or repository anywhere below (a `.DS_Store` of Finder is nobody's): a new part has to be added to `PARTS`,
  here and in `scripts/install`, which keeps an old version by the same rule. An update refuses by the same
  check (`check_installed`), and when the data is in `talia-app` or `talia-apps`, before anything is fetched
  and again right before the folder is moved. `scripts/install` refuses by the rule, too, before it copies.
  New data is not put there: `serve`, `service install` and `import --to` refuse a folder below `talia-app` or
  `talia-apps` (`misplaced`); one that has a database there still starts, and says how to move it out. The script only with exactly talia's
  text. Under the lock (`talia-apps/.lock`, one for update, install and uninstall) it looks again at all that was shown and at who uses a version, its
  program or its web app; then the service goes, and the versions, each first renamed to what `scripts/install`
  calls half a version. Each is looked at once more just before, because a stop can take minutes. The link and
  the command are last, so an uninstall that failed can be repeated.
- `fetch.rs`: `talia update`, see "An update from GitHub". `github.rs` asks, `release.rs` chooses,
  `staging.rs` keeps, unpacks and checks, `progress.rs` draws.
- `update.rs`: `talia service update <package>`. It runs `scripts/install`, which is compiled into the
  program (it needs python3), restarts, and waits up to half an hour for the record. A package whose
  program does not run is refused before anything changes, with why (as `scripts/install` refuses it);
  only a program that runs and does not know services is one from before them. Ctrl+C while it waits says
  that the new version stays installed and how to go back. When the new version
  fails, the service is stopped, `scripts/install` points the link at the version that ran before, and that
  one starts. When that fails too, the new one stays the installed one. Going back is the same command
  with the older version's folder.
  Where `talia-app` is the version itself (older installations, and a download that somebody moved there), the folder is first moved beside the versions, with the link in its place: what runs from it
  finds the same files by the same path until the link is switched. Refused while something else than the
  service runs from it.
- **The database around an update.** Before anything stops, the new version is asked for its last migration
  (`talia service last-migration`; not in the usage, older ones are not asked): one older than the data is
  refused, and so is one that has to migrate with no room for the copy. The copy is the one that every
  server makes before it migrates (`talia-store`, `backup.rs`). When the new version fails, only a copy that
  was not there before this command, and that is at the migration from before, is put back. The migrated
  database is moved aside, not deleted. **A version that was ready is never taken back**, because somebody
  can have used it: before a server serves it writes `last-ready` with an id of its own, which stays when it
  has ended, and with `--service` it ends when it cannot. Another id than before the restart says that. The workers of queued turns start a moment earlier, before
  the first project is looked at: a version that fails in between is taken back, and what an agent did in
  that moment is only in the database that is moved aside. The other order would keep a broken version. One that was ready and ended is left to systemd. If the copy cannot
  be put back (another program has the database open), nothing of it is touched and talia stays stopped,
  because the old version would refuse it. Only the database is put back, as upstream's launcher does; not
  `settings.json` or other files that the new version changed. Refused inside talia, whose end would leave nobody to go back.
- In `talia-server`: `options.rs` reads the options of `install` with the server's own parser and
  without the shell's variables; `service.rs` says what the process is; `--service` is how the unit
  starts the server.

## An update from GitHub

`talia update [--channel stable|nightly|preview] [--allow-downgrade] [--yes] [--github-token <token>]
[--base-dir <dir>]`. In this order; nothing that is installed is touched before the last step:

1. **Which release.** `api.github.com/repos/talialabs/talia/releases`, the pages that upstream asks for, and
   of them the first with a version of the channel. The channel is in the version's name
   (`-nightly.<day>.<n>`), as in upstream, and **that GitHub marks a release as a pre-release does not
   count**: a version with a word in its name is one (0.1.0-rehearsal.89), and 0.2.0 is none. It is said. Drafts
   only for `preview` with a token.
2. **Whether.** Already there; older than what is installed or than the program that runs, or that is no
   release (then nobody can tell): only with `--allow-downgrade`. A preview is asked about even with `--yes`.
   Then whether talia is a service, and what would refuse the update later. The restart is asked about.
3. **The files.** `SHA256SUMS`, then `talia-<platform>.tar.gz`, by their numbers in the list; the addresses
   in it are not used. At most the size in the list, and 1 GiB. A break is gone on from, three times.
   Before them, the disk is asked for room for the archive and two packages as large as the installed one.
4. **The digest** of what is on the disk: against `SHA256SUMS`, which has to name the file once, and against
   `digest` in the list, for both files. GitHub gives one for every file uploaded since June 2025, so a list
   without one refuses, before the download, and so does one of another kind than SHA-256.
5. **Unpacking**, through the same open file: only files and folders below `talia-<platform>`, at most 2 GiB
   and 50,000 entries. `VERSION` has to name this release, once, and the head of the program this system and
   processor.
6. **The database**: the new program is run for its last migration, see above. The first of its bytes to run.
   Room for the copy of the database is asked for with the installer's own copy of the package counted.
7. With a service, `talia service update` with that folder. Without one, `scripts/install` alone: it is said
   how to start it, which server (started by hand, or inside the Mac app) still runs and what stopping that
   interrupts, where the old version is, and the command to go back (`ln -sfn <old version> ~/.local/share/talia-app`).

**A web app of one's own** lies outside `talia-app`, for the redesigned one in
`~/.local/share/talia-web-redesign`; an update never renews it. A service that serves a folder inside
`talia-app` that the release does not have refuses the update and names the commands that move it. When
the folder's `.talia-upstream-commit` differs from the version's, `talia update` and `service install` say
so; without the file in both, nothing is said.

Ctrl+C after the first change: nothing goes back by itself. The text says so, with the command to go back.

The folder is `~/.local/share/talia-apps/.fetching`, for the user alone. The lock is held from before it is
made until the new version runs; `scripts/install --locked` gets it as its standard input. It goes on
success, failure and Ctrl+C; one that was killed leaves it to the next update or to `talia uninstall`.

**A kill between two steps**: a `talia-app` that is a folder is renamed into `talia-apps`, then the link is
made. SIGKILL or a power cut between the two system calls leaves no `talia-app`. All of it is there, and
`ln -sfn talia-apps/<commit> ~/.local/share/talia-app` repairs it.

**Requests**: `talia-net` and `talia-tls`; `https` for every address, those of redirects too. The token
(`--github-token`, else `GH_TOKEN`, else `GITHUB_TOKEN`, as upstream) goes to `https://api.github.com` only,
is in no text, and is taken out of the environment of every program that this crate starts. As an option it is
in this process's own arguments, which nothing here can change: the help says so, and the commands that are
suggested set `GH_TOKEN`, where upstream's have `--github-token $(gh auth token)`.

**What the digests are good for.** They show that the file is the one that the release has: a download that
broke, a cache or a file server that gives another one. GitHub's own `digest` also shows a file that was
exchanged without `SHA256SUMS`. They do **not** protect against whoever can change the release: that person
changes the file and `SHA256SUMS`, and GitHub reckons its digest anew. Then only `https` and GitHub's
accounts stand between them and this machine.

**The attestation** would: it says that `release.yml` of this repository built the file, signed through
Sigstore. `gh attestation verify` checks it. It is possible without `gh`: the bundle is at
`/repos/talialabs/talia/attestations/sha256:<digest>`, and what has to be checked is the certificate's chain
to Fulcio's root, its time by Rekor's log or a timestamp, the signature over the statement, the digest in it,
and the workflow and repository in the certificate. That needs Sigstore's roots, which change (their TUF
repository), or a copy of them in the program. Not built. It would not stop somebody who can change `main` and
run the workflow.

**Otherwise than upstream:**
- No answer, or no terminal without `--yes`: nothing changes. Upstream installs without the restart; here
  the next start would then be the new version's first, with nobody there to go back.
- In a terminal inside talia it is refused; upstream hands the switch to a process outside, as here only a press does.
- No exact version as an argument, no mirror (`T3CODE_RELEASE_BASE_URL`, managed policy), and a version that
  was fetched before is fetched again.
- While somebody is asked about a database of more than 32 GiB, Ctrl+C counts only after the answer.

## An update by a press

Upstream: `cloud/selfUpdate.ts`, `serviceProtocol.ts`, `serviceLauncherClient.ts`. There a launcher outside
the server switches the versions. Here systemd or launchd is the only thing outside, so the last part is a
program that they run once.

1. **Looking ahead** (`ahead.rs`, `feature.rs`): a server with `--service`, of a version that `scripts/install`
   put into `talia-apps` from a release, asks GitHub a minute after its start and then every hour, without a
   token. It takes the steps of `talia update` (the same functions of `fetch.rs`, and `check_database`) and keeps
   the package in `talia-apps/.waiting` (`waiting.rs`), synced, with the digest of every file in `release.json`.
   One that failed its checks is not fetched again until the next start; a full disk or a database that could not
   be read does not count. Never for a preview, a build from source, a server that something else may start again, below the Mac app, with
   `--dev-url`, where `talia-app` is still a folder, or where upstream's managed policy (`/etc/t3code/policy.json`,
   a Mac's profile) forbids it or names a `feedUrl`; one that cannot be read forbids it.
   Each look takes the offer back and removes the package when GitHub's newest of the channel is older than it, or
   there is none (withdrawn), when a digest is another, and when it is not newer than both the version that runs
   and the installed one. When GitHub cannot be asked, the offer stays.
2. **Offering**: only while a newer checked release waits, `environment.serverVersion` is
   `talia 0.4.0 (0.5.0 is ready)` and the capabilities `serverSelfUpdate: "boot-service"`,
   `serverSelfUpdateProgress`, `serverUpdateStaging` and `serverUpdateThreadContinuation` are there. At all
   other times it is upstream's version, and the capabilities are absent. What upstream's readers make of the
   sentence is in `tests/upstream/offer.json`. Read, and not run there: `scopedSettings.ts:805`,
   `environmentShells.ts:196-231` (loads the thread list once more when the sentence comes or goes),
   `connection/layer.ts:59`, `outdatedHostUpdate.ts:106,246`, the web's `connection/platform.ts:333`, several
   screens of the phone apps, the server's `cli/pair.ts:562`, and the text of a new triage draft ("v talia …").
   None of them breaks; the words look odd.
   For talia's own app, `capabilities.serverInstallation` says at all times: `release`, and either
   `updatesTo: "newest"` or `cannotUpdate`, the reason in words for a person (`ahead::why_not`, the policy).
   The contract's type drops a kind that upstream does not know, so `talia-config` puts it back into the
   configuration and `ready` (`with_installation`); an older talia has it only in the descriptor.
3. **The press** (`feature.rs`): `server.updateServer` and its stream, with `environment:maintain`. A client
   can name upstream's version, which is what the web app asks for and means the one that waits, or the waiting
   version itself, or one between that and its own, because the hour can have brought a newer one than the client has
   heard of: the one that waits is installed. **A newer release of the server's own channel than waits here** makes it look at once
   (`look_now`): the app was updated, and nobody waits for the hour. It is the hourly look, `ahead::look`, with
   every check and with the channel's newest release as the only one it can bring; the name only says that there
   is something to look for, and what is found has to be that version or a newer one. One looks at a time. A
   release that failed its checks is tried again for a press. A version of the Mac app is out a moment before its
   servers (versions.md): while a release younger than 15 minutes lacks this machine's file or its sums, a press looks
   again every 30 seconds for five minutes, and the event `downloading` carries `note`, words for a person. Why nothing came of it also goes into the journal,
   for a client that lost the connection during the download. An update that fails before the restart, which only the one
   who pressed first is answered, is also told in a `ready` with a new `at` and the outcome: whoever pressed second waits for that. Everything else is refused; no address and no file
   can be named. The answer's `targetVersion`
   is what the next server will say (`talia service server-version` of the package). GitHub is asked once more
   whether the release was withdrawn, for ten seconds at most; no answer does not stop the press. The events
   `downloading` and `installing` carry `updateId` and `targetVersion`, which upstream sends only at the end:
   its clients pass over them, and talia's own app knows its update by them when the connection breaks before that.
4. **Outside the service** (`press.rs`): `talia service finish-update <id>` from the version that runs, as the
   transient unit `talia-update.service` (`systemd-run --user`, no shell) or the job
   `dev.talialabs.talia.update` (`<data>/userdata/logs/update.plist`). It is told only the id, takes the lock and does what
   `talia update` does after the download (`Service::update_under`). Before the first change it compares the
   digests again, and the release with the installed version. It goes back in two cases more: when the new version
   is not ready in 27 minutes (upstream's clients give up after 32, and the way back has to fit in), and when the
   manager cannot start it. While it is at work, `service stop`, `restart`, `uninstall`, `install` and `talia
   uninstall` refuse. It ends well when the service is gone.
5. **Telling** (`journal.rs`): `<data>/userdata/self-update.json` says how far it is. The old server reads it for
   the stages; whichever server runs afterwards puts the outcome into its `ready` event.

**Who restarts what when the program outside is killed, or cannot do a step.** systemd starts it again after 2 s,
five times in all, then starts `talia.service` (`OnFailure`); launchd starts it again until it ends well. The
journal is read under the lock, and the program goes on from it:

| status | killed there: what runs meanwhile | what the next one does |
|---|---|---|
| `pending` | the old version | begins again |
| `begun` | the old version | installs, or restarts if that is done |
| `installed` | the new version, or the manager trying it | looks after it, goes back if needed |
| `going-back` | nothing, or the old version | walks the way back again, database first |
| `committed`, `rolled-back`, `failed` | | nothing |

It goes on only while the installed version is the record's release or the one from before; otherwise somebody has
installed another one, which stays. The journal counts the tries, because launchd does not. A way back that fails
five times ends as `failed`, and the service is started with what is installed then. python3 is looked for before
the first change and once more before the new version is stopped.

A server says `rolled-back` only when it is the version from before. Another one that finds that journal, such as
the new version after a power cut on the way back, says `failed`, and which version runs.

The way back passes `--back` to `scripts/install`: without it a version with a part that the old one does not
know (`PARTS`) could not be left, and talia stayed stopped. `tests/trial/run-press` found that; it held for `talia update` too.

**The gaps**, where nobody goes back by itself:
- The machine goes down between the switch and the new version's `ready`, or on the way back before the switch: the
  service starts with the machine, in the new version. Nothing of a program outside is left after a start.
- The program outside is killed five times after the switch, or cannot look after the service five times (the
  manager does not answer, python3 is gone): systemd starts the service with the new version.

The old version is on the disk, and `talia service update <its folder>` goes back.

**Wrinkles of the sentence**, all from upstream's clients as they are:
- An open tab sees the offer after its next load or reconnect: a version that changes within one connection
  makes the client drop its live config, so nothing is pushed.
- The web app's button names `0.1.17`, and says "Reconnected on t3@0.1.17." afterwards. The native app names
  the waiting version.
- After a way back the sentence has to be the same as before the press, or the client forgets the failure. So
  the package that failed stays, and is offered again until a newer one is there.
- A newer web app of upstream's asks for its own version and is refused, with words that say what to do.
- The desktop app of upstream's names `t3 update --channel nightly` when somebody switches its track.

## An update of a server without a service

`by_hand.rs`. The same steps, with `Detached` in the place of systemd: it ends the process (TERM, KILL after two minutes) and
starts the installed talia with the same arguments, folder and environment, in a session of its own. The program that does
it is `talia service finish-by-hand <id> <data>`, of the version that ran; it has `self-update.lock` as its standard
input and its number in `self-update.pid`. Nobody starts it again, so it goes through its tries itself.

The next server takes the port of the one before, also on the way back, because its clients know it by that. Where neither the
arguments nor `T3CODE_PORT` choose one, that is `--port 0 --port <port>`: the last one counts, and by the first one the next update
knows that the server may have any. It gets any when another program has taken the port meanwhile.

**A version that is installed already** and newer than the server (somebody ran `talia update`, which restarts only the service, or
another server of the same installation brought it) counts as what waits (`ahead::installed`). Nothing is fetched and GitHub is not asked,
also not whether it was withdrawn: it runs from the next start on anyhow. The policy, the channel, the database and the way back are as ever; the
journal begins at `begun`. There is one installed version for all servers of an account: a way back makes the older one that for all of them, and
another one that runs the newer version goes on with it until it is started again.

A server says `updatesTo` only where it can be told that nothing else would start it again (`by_hand::why_not`):
- talia's app started it over SSH, by the note `ssh-launch/<app>/server.pid`; or, on Linux only:
- it has no terminal (tmux gives one), its parent is init, the user's systemd or the program of an update that has just started it, its
  group is that of a sign-in or none, and it is in no container. Where `/etc/inittab` has a `respawn` line that names talia, init counts as
  somebody else; a line with a script of another name is not seen.

A Mac says none of that in a way that could be relied on, so there only the first counts. Whatever cannot be read counts as
somebody else's. A service that is installed as well rules both out: two would want the data.

`talia service take-over <app> <release> <id> <installed>` is for servers from before this, which the app's script calls after `talia
update`. It checks the note, the policy, the channel and that the installed release is at least the one that is named, and that the new one runs and can read the
data. Whatever fails before the server is stopped puts the link back to `<installed>`, the version that was installed before the `talia update`, which can
be newer than the one that runs. How it ended is in `ssh-launch/<app>/update` and in the journal.

**The gap**: the program is killed, or the machine goes down, after the old server was stopped. Nobody goes on by himself.
- A server that the app started over SSH: at the app's next connection the script finds the open journal and no server, and calls `talia service
  finish-left <data>`. That looks after the new server if it still starts, else starts the installed version, and goes back when that fails.
  When a server was ready since, it only closes the journal: somebody can have used it. Until that connection no server may run.
- One that somebody started by hand stays down, or the new version goes on starting with nobody to go back. `talia serve` starts what is
  installed, and the link `talia-app` put back on the older folder goes back (docs/running.md, "How to go back").

## The service

**What it changes on a machine:** `~/.config/systemd/user/talia.service` (the folder is the manager's
own answer, not the shell's `XDG_CONFIG_HOME`), the link that enables it, and whether it runs.

**`--service`:**
- No pairing link is made or printed: the output is the system's journal, which members of `adm` read.
  `talia pair` makes one when somebody asks.
- Once the log file is open, nothing is logged to the output, because only the file has secrets cut out.
- An address of `--host` that the machine does not have yet (a VPN that comes up later) is waited for,
  and so is a name that cannot be looked up yet.
- The text of a panic goes to the log file only.

**The unit:** `Restart=always` after 5 s, and after five ends in 15 minutes it stays down (upstream: in 5
minutes, which a server that needs a minute to fail never reaches). Exit 78, another server has the
folder, is not tried again. `KillMode=mixed`: the server ends its agents itself, what is left is killed.
`OOMPolicy=continue`: a killed agent does not end the server. `CPUWeight=100`, what other apps have; upstream
gives its server 1000 (`bootService.ts`). The agents are in a slice of their own at weight 10, so the server has
ten times theirs. Without scopes they are in the server's group and get no more than one other app. An update
does not write the unit anew: one installed before has 10 until `service install`.

**Order of `install`:** program, web app, unit text, another data folder, the lock, the port, lingering
(turned on without a password where the machine allows that); then write, `daemon-reload`, `enable`, `restart`, and wait for the record with the process's id. When the
start fails, the log's errors are shown, and the unit from before is written back and started. Without one
the service is stopped, so that it does not go on trying. A new address on the same port is tried first,
except that `0.0.0.0` in the place of one address (or the other way round) cannot be: then only whether
the machine has the address is tried. From a terminal inside talia, install ends with the server and puts
nothing back.

**Old versions** are removed by `scripts/install`: not the new one, the one before, one that a process runs
from, one that was installed or in use within the hour, and one that something names which starts programs for
the user (services with their drop-ins, links and scripts on the `PATH`, desktop entries, the shell's
profile, the crontab). A file that cannot be read counts as one that names them all. Upstream keeps a
list of its launchers for the last.

**Another version:** `scripts/install` refuses one whose `--help` does not name `talia service` while the
unit is there, because it would be down after its next restart.

## On a Mac

The plist is `~/Library/LaunchAgents/dev.talialabs.talia.service.plist`. `unit.rs` writes and reads both kinds.
What launchd answers was measured on GitHub's Mac (macOS 15, Intel), because its manual does not say:

- It reads the plist only when the job is taken in, so every restart is `bootout`, waiting until `print` no
  longer finds the job (two to three seconds, `bootout` does not wait), and `bootstrap`. `bootout` kills
  the job's process group, and with it a `talia service restart` typed in a terminal inside talia. So these
  steps run in a shell that goes on when the asker is gone. It needs a session of its own, not only a group:
  the server ends all that is in the session of a terminal. macOS has no `setsid`, so its `perl` does that.
- A program that is not there and a server that ends with 78 look the same (`last exit code = 78: EX_CONFIG`).
  The record of the owner tells them apart. launchd has no word for "do not try again", so both are tried for
  ever, as upstream's; `status` says why. Each try waits up to 10 s for the folder first (`talia-server.md`), and
  during that `status` says that talia is starting or waits for another one.
- `bootstrap` of a job that is there, and of one that was disabled, both answer 5 "Input/output error".
  So every restart enables the job first and tries again for ten seconds: once the old one is out, nothing
  else would bring talia back before the next sign-in.
- A restart that was left with Ctrl+C goes on by itself. Its id is in `logs/service.restart`, and it starts
  talia only while the id is there: `stop` and `uninstall` remove it, a newer restart writes its own.
- The job is the user's, but its file is looked for below `HOME`. `print` says where the file of the job is
  (`path`), and a job of another home is refused by every command, as on Linux. A job whose file is gone is
  removed by `stop` and `service uninstall`.
- `bootout` can answer 36 "Operation now in progress" (from the review, not measured): `stop` goes on looking.
- `XPC_SERVICE_NAME` reaches only the job's first process, so whether a command runs inside talia is seen by
  its parents (`ps`).
- No `EnvironmentFile`: `service_env.rs` in `talia-server` reads `service.env` as systemd does (its test has
  systemd's own answers) and starts itself again with it, once, before anything else is done. The variables
  are in no plist.
- No journal: the output goes to `logs/service.log`, which is cut at the next start when it is over 1 MiB.

## Where it differs from upstream

- The unit runs the server itself through the link `~/.local/share/talia-app`. Upstream has a launcher
  between them that updates the server from the web app and goes back when the new one fails.
- Upstream refuses an update from the web app when the database has more than 32 GiB, because its older
  launchers go back after a fixed time. talia waits half an hour and then leaves the new version alone, so
  it says so, with the time to expect, and asks when somebody is there.
- Upstream's service prints its pairing link into its log.
- `install` takes all options from its command line; upstream's come from `service.env` and flags of `up`.
  So a `T3CODE_LAN` or `T3CODE_HOST` in `service.env` changes nothing, and `status` does not look for it.
- `up` asks upstream's question as lines with numbers to type, not as a list with keys. A version that waits for
  a restart is not a reason to ask when only Talia Connect changes.
- `up` refuses what `install` would refuse at once (files, update, data folder, port) before the sign-in. When a
  later step fails it turns Talia Connect off again if it had turned it on, also on a new machine, where
  upstream leaves the link. A no to Talia Connect also ends an open request; upstream's leaves that.
- `up` without a terminal on a machine that has a service changes nothing that is not named, but starts a
  service that is down, as upstream's. It does not restart a server for a newer version alone, which
  upstream does: that version may not start, and nobody is there.
  `service.env` in the data folder also exists here, read by systemd (`EnvironmentFile`), not by talia.
- After `daemon-reload` upstream's script gives systemd-oomd its watch back (`RESTORE_OOMD_WATCH`). Kept
  word for word: without it, installing talia would switch off that protection for T3 Code as well.
- **`service protect` is refused while the agents are in the service's own group**, which is so when
  `TALIA_AGENT_SCOPES` turns their groups off: they would take the server's score (-900) and be kept in memory with
  it. The variable is looked for in the environment of the server that runs; not set there, the groups are on. For
  the same reason `MemoryLow` and the weights are in the drop-in, where upstream has them in the unit. Also refused when systemd did not let the server make them, and
  when the server that runs is an older one whose terminals and preview browser are still in its group.
  `talia-agent-scope` says all that in `agent-scopes/on`. When scopes stop working after `protect`, the next server
  gives itself the usual score, so that its agents are not spared.
- Only agents, terminals and the preview's browser have scopes. What else the server starts is in its group: `git`
  with the hooks of a repository, the steps of a workflow and the check of a schedule, the browser that draws one
  picture, the device hub with its emulators, dictation, editors, updates of agents, and the short starts of an
  agent's program that ask for its models or write a title. All of it would have the server's -900, as upstream's
  has but for the repack after a fetch. talia's protected server looks every two seconds and gives everything in the
  group of `talia.service` that is younger than itself the agents' 300 (`give_others_their_score`). An editor and
  Chrome get it at their start (`not_spared`), because Chrome, and an editor from a snap, move to a scope of their
  own. Another program that leaves the group within two seconds would keep -900; none is known. **It still shares the memory that is kept for the
  server** (`MemoryLow`, 1.5 GB), so a build in a hook of `git` can use that up.
- `service protect` gives ssh memory but no score. sshd sets -1000 for itself and starts every session with the
  score that it was given: upstream's -900 would spare whatever somebody builds over SSH. The root script has a
  `umask`, because files that only root can read could not be shown or undone. `--undo` gives the usual score
  only to units that had one from here.
- `uninstall` refuses while a talia started by hand has the data or a version, or while `protect` is set up.
  Upstream removes everything under both.
- systemd's manager is the user's, whatever `HOME` is. A unit whose program is in another home is another
  installation's: every command refuses it and names the way to remove it when the home was moved, `status` says
  what runs here all the same, and `talia uninstall` leaves it.

## Missing

In the order in which a person would miss it:

1. An update was never tried with GitHub itself, neither `talia update` nor one by a press: talia has no
   release yet. The unit of the program outside was never run by a real systemd or launchd: only its options were
   read by systemd 255 (`systemd-run` against a bus without a manager).
2. On a Mac: agents that left talia's process group outlive a restart (`macos.md`), and nobody has seen it
   come back after a sign-out and sign-in, which GitHub's machine cannot do.
   On both systems: when the terminal goes in the seconds in which a failed update is taken back, talia can
   stay down until the next start of the machine or sign-in; `service restart` starts it.
3. `talia update <version>`. The offer to install the command (`offerCliInstall`) is for upstream's `npx`.
4. After an update that changes the unit itself, only `service install` writes the new one.
5. Windows.

`service protect` was tried on Ubuntu 24.04 (systemd 255) with `sudo` that asks nothing. Not tried: a reboot, a
`sudo` that asks for a password, a machine whose memory really runs out, another distribution, two protected users.

## Proof

- `tests/it`: every command against a scripted `systemctl` and `loginctl`, in a temporary home. The
  programs are found by a `PATH` of the test's own, so the machine's systemd is never asked.
- `tests/trial/run-protect`: agent scopes and `service protect` on the real systemd, as root where `protect` asks for
  it. Seen on 2026-12-23, with an agent, a terminal and the preview's browser running each time:
  - At once: the user's manager -900 (100 before), `MemoryLow` in its place. sshd kept its -1000.
  - After `service restart`: the server -900 (200 before), agents, terminals and the browser 300, another service of
    the user 200, `service status` "on".
  - After `systemctl restart user@<id>`: talia came back by itself, and all of that again.
  - Restarted with the scopes off: the server took 100, and `status` said what is wrong.
  - `uninstall` refused until `--undo`. After that no file was left, the manager had 100 and `user.slice` kept
    nothing at once, the server had 200 after its restart.
- `tests/it/fetch.rs`: `talia update` against a server that answers as GitHub does, and `tests/upstream/update.mjs`
  for what upstream's own code asks, chooses and draws.
- `tests/it/press.rs`: an update by a press, with the feature in a small server and the program outside in the test.
- `tests/trial/run-press`: the same over the wire with real servers, a GitHub on this machine behind a proxy, and a
  stand-in for systemd. Whether a client offers it, and what it makes of the end, is upstream's own web code there.
  With `--old` the first server is a released program; `linux-update-trial.yml` does that with rehearsal.65 and .88, which go to 0.2.0.
- `crates/talia-server/tests/it/service.rs`: the real server with `--service`.
- `tests/it/mac.rs`: the same against a scripted `launchctl` that answers what was measured. It runs on Linux too.
- `tests/trial/run-mac`: the real launchd, on GitHub's Mac. It refuses to run where talia is installed.
- `tests/trial/run`: the real systemd, on a machine to throw away. It refuses to run where T3 Code or
  talia is installed, and removes everything. See its head.

## What surprised me

- The journal finds the unit of a line by asking for the process that wrote it. One that ended at once is
  gone by then, and its last words have no unit: seen on a machine with a load of 69. So they are also looked
  for by the name of the program.
- `systemctl restart` is one job of the manager, so `talia service restart` in a terminal inside talia
  works although it is killed on the way. `uninstall` would be killed half way and is refused there.
- systemd takes `~/.local/share/talia-app/talia` through the link at each start, and the server resolves
  it once, so a switched link changes nothing until the restart.
- `systemctl show` quotes a path that has a space or a sign of the shell (seen with systemd 255), also in
  `UnitPath`. Read without that, a home with a space gave the runtime folder, which a reboot empties.
- `server-runtime.json` has no `host` for `--host ""`, as upstream's, so such a server, which listens
  everywhere, looks like one that only this machine reaches. The service always names a host.
