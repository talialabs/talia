talia runs Claude, Codex, Antigravity, OpenCode, Kiro and agents from the ACP Registry, with
the logins you already have (Antigravity wants its own, under Settings → Providers). Threads of
other agents that came with an import can be read, and go on with one of these: click the model
below the message field, choose one, and send; it is given what was said so far. T3 Code stays
as it is, and going back to it is just using it. What does not work yet is
[below](#what-does-not-work-yet).

The commands below take `~/.local/share/talia-app`, the installed version (see
[Updating](#updating)), as given. Do not build it again before the first try: that takes ten
minutes or more.

1. **On your laptop**, in a normal terminal and not in one of T3 Code's own (which ends when
   T3 Code restarts), sign in to the machine talia is on, and leave this open:

       ssh -L 4773:127.0.0.1:4773 <machine>

   `<machine>` is what you always write after `ssh` to get there. If it says that 4773 is in
   use, on either side, write 4774 for it here and in step 4.

2. **There**, open tmux, so that talia outlives the connection:

       tmux -L talia new -As talia

   `-L talia` gives it a tmux server of its own. One that an agent of T3 Code started ends
   with that agent, and everything in it too.

3. **Import, before the first start.** T3 Code can go on running, and nothing of it is changed:

       ~/.local/share/talia-app/talia import

   With a large database this can take a minute or two while agents are busy: let it run. A T3
   Code that is newer than talia can be imported too, as long as it only added to its database. If it changed
   something that talia reads, the import refuses it, says what, and copies nothing.

   Read what it prints: which threads could not be copied as they are, what was stopped or
   switched off in the copy, which secrets have to be entered again, what was left out. What it
   ends, it ends in the copy: T3 Code and its agents go on. "Nothing was imported" is followed by
   the reason.

4. **Start it:**

       ~/.local/share/talia-app/talia serve --port 4773

   It is ready in a second or so and keeps this terminal.

5. **Open the link** after `Pairing URL:` in the laptop's browser. It works once and for five
   minutes; for a new one, press Ctrl+C and start again. The imported threads are on the left.
   Just after a large import the first page can take a minute; later it takes seconds.
   Lines with `WARN methods: missing`, or with "is not available on this server yet", can be
   ignored: they name what talia cannot do yet.

6. **Leave it running** with Ctrl+B and then D, or just close the window. After the laptop was
   closed, do step 1 again; the page connects by itself, or reload it. `tmux -L talia attach`
   comes back to the server. If that finds none, do steps 2 and 4 again: the browser stays
   signed in, and a turn that was cut off goes on ("T3 Code restarted and resumed this turn").

Ctrl+C, a closed terminal and a signal all stop it in order, and turns that ran go on at the
next start (the setting "Continue threads after restarts", on as in T3 Code).

To have talia start by itself, also after a restart of the machine, go on with
[As a service](#as-a-service).

**The redesigned web app** (`scripts/package.sh` does not add it) works on the same data. Keep it in
`~/.local/share/talia-web-redesign`, beside the versions: an update never renews it, and leaves it
where it is. One that is in the installed version is copied there once with
`mkdir -p ~/.local/share/talia-web-redesign && cp -R ~/.local/share/talia-app/web-redesign/. ~/.local/share/talia-web-redesign`.
Press Ctrl+C, start talia like this, and reload the page; without `--static-dir` it is the usual one
again:

       ~/.local/share/talia-app/talia serve --port 4773 --static-dir ~/.local/share/talia-web-redesign

More on the import:

- A folder that talia already uses is refused. To import again, stop talia and add `--replace`:
  that puts away everything made in talia since, accounts and threads too, in
  `~/.talia/userdata.backup-<time>`, and starts again from what T3 Code has now.
- Until an import is done, also the first one, talia does not start on that folder and says that the
  import is running. talia's own service stays stopped on Linux after that: `talia service restart`.
- One thread with a damaged record does not stop the import, which names it and what of it is damaged.
  A thread that the list on the left cannot show is not copied, because the whole list would
  stay empty. One that was at work is copied with its work stopped, but may not open or take a message.
  Other damage is found only where it stops a thread at work from being ended: damage in the finished
  part of that thread, or in a thread that was not at work, is copied as it is and not named.
- It says first how much free disk space it needs while it runs, and how much of that stays in use afterwards. If there is less,
  it copies nothing, and says on which disk how much more to free. On a Mac, and on Btrfs or XFS, the new talia shares its data with
  T3 Code's files where both are on one disk: that takes next to nothing at first, and more as either app goes on. Elsewhere, and for a
  database that T3 Code made before 0.1.10, which is written anew, it takes about
  a third more than what `~/.t3/userdata/statev2.sqlite` holds. The database of a T3 Code before 0.1.17 takes more, for a new index of its messages. What can be done when it does not fit:
  - Import to another disk: `talia import --to /Volumes/other/talia`.
  - Delete old tool calls and reasoning in T3 Code, 0.1.18 and newer, if you do not need them: Settings, Labs, "Delete old tool calls". They are gone for good.
  - `TMPDIR` names a folder on another disk for what is sorted meanwhile.

  Two Btrfs subvolumes of one disk are counted as two disks, so leave room there.
- A database of 5 GB took 15 to 18 seconds here with little else going on, one of
  1 GB up to 70 seconds on a busy disk.
- A thread that T3 Code was moving to another machine stays here and the move ends. The import names it:
  T3 Code may finish the move, so look on that machine before you go on with the thread.
- Ctrl+C stops it, and nothing of T3 Code is changed. The half copy stays until the next
  `talia import`, which removes it; without one, `rm -r ~/.talia/userdata.importing-*` does.
- Without an import talia starts empty, and "Add project" is the first click: `serve <folder>`
  makes no project by itself.

## As a service

After the first try, this takes the place of tmux (steps 2, 4 and 6 above): systemd starts talia
with the machine and again after a crash. On a Mac launchd does it, see [On a Mac](#on-a-mac).

1. **Stop the talia in tmux**: `tmux -L talia attach`, then Ctrl+C. Turns that ran go on in step 2.

2. **Install the service**, with the options you gave `serve` (`--port`, `--host`, `--lan`,
   `--static-dir`, `--base-dir`, `--log-level`):

       ~/.local/share/talia-app/talia service install --port 4773

   For the redesigned web app add `--static-dir ~/.local/share/talia-web-redesign`. It says what is
   missing before it changes anything. It turns lingering on, which lets your services run while you are
   not signed in; where that needs your password it names `sudo loginctl enable-linger`: run that once and
   then this again. With `--host` or `--lan` it shows
   the address for other devices and says what plain HTTP means.

3. **Reload the page.** The browser stays signed in. For another one, this prints a link and a QR code
   (with `--base-dir <folder>` if you gave one; the install shows the command):

       ~/.local/share/talia-app/talia pair

The other commands, each after `~/.local/share/talia-app/talia`:

- `service status`: whether it runs, since when, which version, the address, and where the log is.
  When it does not run, it says why.
- `service restart`: also starts it when it is stopped, and takes a version that was installed since.
  Turns that ran go on, as after Ctrl+C.
- `service update <package>`: installs a new version and restarts with it, see Updating.
- `service stop`: until the machine starts again, or `service restart`.
- `service install` with other options changes them. It takes all of them from what you write: one that
  you leave out goes back to its usual value, and it says what it changed. If talia does not start with
  the new ones, those from before are put back. It writes the whole unit file anew: lines of your own
  belong into `systemctl --user edit talia.service`, which install and uninstall leave alone. An update does not
  write the unit file anew: what a new version changes in it comes with `service install`.
- `service uninstall` stops talia and removes the service; your data stays.

**For your phone or a second computer:** `~/.local/share/talia-app/talia up` asks which ways are to be open:
Talia Connect (with your account, from anywhere) and the local network with the tailnet (with a pairing code). It
sets the service up for it (and installs it if there is none), and leaves its other options as they are.
`up --connect`, `up --no-connect`, `up --lan` and `up --no-lan` do it without the question. For the network, like
`install`, it writes the unit file anew, and says before the restart which lines of yours go. If another
version was installed since, the restart takes that too: `up` says so first, and with `--yes` it does not
restart for a version alone. Then `pair` gives the code for the device. `status` shows who can reach talia,
also one that you started by hand, with `--json` for scripts.

**From anywhere, with one command:** `talia connect` signs you in, runs talia in the background if it does not run
yet, and waits until other devices can reach the machine; when they cannot it says why and fails, but not for a
new address that needs some minutes. Once they reach it, a terminal also shows a QR code for your phone, with the
address of the page alone. `talia connect status` looks again at any time. A talia that runs is not
restarted. On a machine where you do not
want to sign in, such as a server or one that an agent sets up, `talia connect --for you@example.com` asks your
account to add it: it prints a code, which you compare and approve on a device that is signed in, also hours later.
The command does not wait for that. `talia connect request status` says how it stands, `talia connect unlink` ends
it. Where no service can run, as in most containers, both say which command to keep running. `talia connect --help`
has examples.

**Only `talia`:** `~/.local/share/talia-app/talia install` makes the command `talia` in `~/.local/bin`, and says
what to type when that folder is not on your `PATH`. After that `talia service status` is enough.

**When agents fill the machine's memory** (Linux), `service protect` is to keep talia's server running: the
kernel takes memory from the agents first and ends them before it. It needs the agents in groups of their own,
which they are unless `TALIA_AGENT_SCOPES` turns that off (see below), and refuses without, because what agents,
terminals and the preview's browser start would be protected with the server. It shows every file it writes, asks, and uses `sudo`
for those of the machine. After one more `service restart` it is complete: `service status` then says
"Memory protection: on" and "OOM score: -900". What runs beside the server and is no agent, terminal or preview, such
as the hooks of a repository when you commit from the app or a workflow's steps, is ended before the server too, but
uses up the memory that is kept for it (1.5 GB). `service protect --undo` removes the files. Tried on a rented
machine with Ubuntu 24.04 (systemd 255), also over a new start of the user's systemd, not over a reboot.

**To remove talia:** `~/.local/share/talia-app/talia uninstall` stops and removes the service, the command and
every installed version, after it has shown them and asked. Your data in `~/.talia` stays, and so does a folder
among the versions that has something of yours in it. It refuses while another talia runs from one of them.

**Back to tmux:** `service uninstall`, then the command that it prints, in tmux as in step 2 of the
first start.

If talia ends five times within a quarter of an hour, systemd leaves it down until `service restart`.
Everything that was started inside talia (terminals in the app, a tmux that an agent started) ends when
the service stops or restarts.

**Beside T3 Code:** when the processor is short, talia with its agents gets the share that all agents of
T3 Code get together. Its memory has no limit. If its agents use all of the machine's, the kernel ends
programs, and it can choose agents of T3 Code first. To set a limit, for example 16 GB, write
`[Service]` and below it `MemoryMax=16G` into `systemctl --user edit talia.service`, and `service restart`.

**A service does not see what your shell exports**, except `PATH`, `JAVA_HOME` and
`T3CODE_FEATURE_FLAGS`, which talia asks your login shell for. If your agents need another variable,
such as `CLAUDE_CONFIG_DIR` or `ANTHROPIC_API_KEY`, write it as `NAME=value` into `~/.talia/service.env`,
run `chmod 600 ~/.talia/service.env`, and `service restart`. `service install` names those that your
shell has and the file has not. An SSH key that only your laptop's agent holds is not there either:
`git push` over SSH needs a key on this machine.

### On a Mac

The commands are the same, and the file is `~/Library/LaunchAgents/dev.talialabs.talia.service.plist`.
What is different:

- talia starts when you sign in to the Mac, not when it is switched on, and ends when you sign out.
  `service install` needs you signed in at its screen: over SSH alone there is no session to put it in.
- A talia that cannot start is tried again every few seconds for as long as it takes, also when another talia
  has its data. `service status` says why; `service stop` ends the trying.
- `service stop` lasts until you sign in again, or until `service restart`.
- What the server says before its log is open is in `~/.talia/userdata/logs/service.log`.
- `service.env` is read by talia itself, with the same rules.
- `launchctl` has nothing like `systemctl --user edit`: lines of your own in the file go with the next
  `install` or `up`.
- `service update` and `scripts/install` need `python3`, which comes with Apple's command line tools
  (`xcode-select --install`).

## Updating

**From a release**, once there is one, as a service or not:

    ~/.local/share/talia-app/talia update

It finds the newest release on GitHub, checks what it downloads and installs it. As a service talia then
restarts, after a question (`--yes` asks nothing), and goes back when the new version does not start, as
below. Without a service it says how to start the new one, and the command to go back to the one before.
Stopping talia interrupts its agent turns and terminals. Data of yours inside `~/.local/share/talia-app` has
to be moved elsewhere first: this and `scripts/install` refuse until then, and say how. `--channel` follows another channel;
`--allow-downgrade` also takes an older version, and is needed once to come from one that you built. For a
release that is not public: `GH_TOKEN="$(gh auth token)" talia update`.

**By a press.** A talia that came from a release looks for a newer one of its channel by
itself: a minute after it starts, then every hour. It downloads and checks it, and installs nothing. From then
on the web app shows that the server can be updated, when you load it the next time, and so does talia's own app. The web app
names the version of T3 Code that talia is a server for (`0.1.17`) on its button; the server's version beside
it says what you get: `talia 0.4.0 (0.5.0 is ready)`. A press restarts talia with the new version, and when that
does not start, the one before runs again and you read why. That can take half an hour, and `service stop`,
`restart` and `uninstall` refuse meanwhile. Only somebody who may maintain the server can press.
`talia update` in a terminal does the same at any time.

talia's own app does not wait for the hour: when it is of a newer release than the server, its press names that
release, and the server downloads and checks it then.

When a press fails, nothing has to be repaired: talia runs, and the update can be pressed for again. If the
machine loses power in the moment in which it installs, `talia service status` says what runs, and
`talia service update ~/.local/share/talia-apps/<version>` goes back to the version before.

It offers nothing when you built talia yourself, run a preview, or when your organisation manages updates of
T3 Code on the machine. A talia that you started by hand is replaced by a press too, with the options it had, but
only where nothing else would start it again: not in a terminal or tmux, not in a container, not under a unit or a
supervisor of your own, and not on a Mac. Otherwise it says why, and what to do. It comes back on its port. Nothing
starts it by itself when the machine loses power meanwhile: start it again as you did before.

**A machine that talia's app reached over SSH** goes with the others: one press of "Update" in the app brings its
server to the same release. An older one that cannot be asked is updated by its own `talia update`, which the app has
the machine run. It goes on there when the connection breaks, and the version before runs again when the new one
does not start.

**When the two versions no longer fit together**, the app cannot connect, and its row of the machine under Settings →
Environments says which side is the older one. An older server has "Update" there when the app reached it over SSH, and
otherwise "Copy update command": run that on the machine and press "Reconnect". When the app is the older one it has
"Update this app".

**As a service**, in a checkout of talia with everything committed; talia goes on running until the
new version is installed:

    scripts/package.sh
    ~/.local/share/talia-app/talia service update target/package

It installs the package as `scripts/install` below does, restarts talia with it, and waits until it is
ready, with a large database up to half an hour (it says before the restart when that is to be expected). If the new version does not start, it says why, installs
the one from before again and starts that. If the new version had changed the database by then, the database
from before is put back too, and the changed one is kept beside it as `statev2.sqlite.failed-update`: talia
does not use it, and you delete it when you miss nothing. That happens only within this command, never
later. A package that is older than your data, or a disk without room for the copy of the database, is
refused before anything stops. `service status` shows the copies that are kept, their size and age.
Afterwards it prints the command to go back, which is the same
one with the folder of the version before. Run it in a terminal of your own, not inside talia: the restart
would end it. The first version that has `service update` is
installed the way that follows.

**What you install**, in a checkout of talia with everything committed; talia can go on running:

    scripts/package.sh
    scripts/install target/package

The first builds what is checked out into `target/package`, in ten minutes or more. The second
copies that to `~/.local/share/talia-apps/<commit>`, checks the copy, and points
`~/.local/share/talia-app` at it. It writes to no version that is there, and starts and stops
nothing. The redesigned web app is not built by either, and neither renews it: it stays in
`~/.local/share/talia-web-redesign`.

**What you restart:** talia, when it suits you. As a service:
`~/.local/share/talia-app/talia service restart`. In tmux: `tmux -L talia attach`, Ctrl+C, start it
again as in step 4. Then reload the page; turns that ran go on. Until then it runs the version it was
started from, web app included. `~/.local/share/talia-app/talia --version` says what is
installed, and the log says at each start what runs. (A talia from before this that was started
with `--static-dir` through `talia-app` does follow the link: `scripts/install` then asks you to
stop it first.)

**How to go back:** run the command that the update or `scripts/install` printed, and restart. Without it:
`ls ~/.local/share/talia-apps` shows the versions, and with talia stopped
`ln -sfn talia-apps/<version> ~/.local/share/talia-app` makes one of them the installed one. (A version from before
`talia service` cannot run as one: `scripts/install` then asks for `service uninstall` first.) The version
before stays. Older ones are removed by the next install, but never one that something runs from, that a
service, a link or script of yours on the `PATH` or your shell's profile names, that has something of yours
in it, or that was installed or in use less than an hour ago.

One case needs another command. A talia that was built from source before the downloads held
`scripts/`, and that `talia update` brings to a download that does not start, cannot put itself back and
stays stopped. Run `~/.local/share/talia-apps/<new>/scripts/install ~/.local/share/talia-apps/<old>` and
then `~/.local/share/talia-app/talia service restart`.

If the newer version changed the database, the older one does not start: "This talia build does
not support database migration …". Before talia changes the database, it copies it to
`~/.talia/userdata/statev2.sqlite.before-<number>`, says so, and keeps those from before the last two
updates. That needs one and a half times the database's size free, or it does not start. To go back to
the copy, stop talia, and paste this with the number of the copy in the place of `NUMBER`:

    cd ~/.talia/userdata &&
    copy=statev2.sqlite.before-NUMBER &&
    { test -f "$copy" || { echo "There is no $copy in $PWD."; false; }; } &&
    kept=$(mktemp -d newer-XXXXXX) &&
    { cp "$copy" "$kept/copy" || { rm -r "$kept"; echo "There is no room for this. Nothing was changed."; false; }; } &&
    mv statev2.sqlite "$kept/" &&
    { test ! -e statev2.sqlite-wal || mv statev2.sqlite-wal "$kept/"; } &&
    { test ! -e statev2.sqlite-shm || mv statev2.sqlite-shm "$kept/"; } &&
    mv "$kept/copy" statev2.sqlite &&
    echo "What was there is kept in $PWD/$kept."

It stops at the first thing that fails, and moves nothing when the copy is not there or the disk has no room for
a second one of it. The copies stay where they are, so this works a second time too, with a `newer-` folder of its own each time; the next
update makes the copy of that number anew from what you have then. `service status` names the copies with their folder and age; they are elsewhere if `statev2.sqlite` is a
link, and then these commands belong into that folder, with the name the file has there. If the last update
was started several times and did not finish, there can be several from that time: the lowest number of
these is the one from before it. What was
done since that update is not in the copy; it stays in the `newer-` folder. Sessions you revoked since are good again
in the copy: revoke them again.

After going back to a version before 0.1.0-rehearsal.40 the search within a thread fails, until you run this once with talia stopped:

    cd ~/.talia/userdata && python3 -c 'import sqlite3; sqlite3.connect("file:statev2.sqlite?mode=rw", uri=True).execute("CREATE INDEX IF NOT EXISTS idx_orch_events_stream_sequence ON orchestration_events(aggregate_kind, stream_id, sequence)")'

## When something goes wrong

What talia logs is also in `~/.talia/userdata/logs/talia.log`, with older parts in
`talia.log.1` to `.4`: 50 MB at most, readable by you only. The pairing link is never in it,
and passwords and keys that it recognises are cut out. **One sentence and the time it happened
is enough to report a problem**; the times in the log are UTC.

When a machine cannot be reached through Talia Connect:
[what to look at, for each cause](connect-troubleshooting.md).

## Opening it from elsewhere

- A browser that opened talia's own link stays signed in for thirty days, over restarts too.
  A phone, the desktop app or another browser (over https) that adds this server as an
  environment with a link holds a token tied to a key of that device, and stays signed in as
  long as it comes back within thirty days. To sign in another one,
  run `talia pair` while talia runs: it prints a new link and a QR code. For a phone or a
  second computer start talia (or install the service) with `--lan`. The link and QR code a
  starting server prints are for a browser that opens them: a phone or the desktop app that
  adds the server with them is signed out after an hour, so use `talia pair` for those. The
  public link of your own tunnel (below) is good for them too.
  `talia auth session list` shows who is signed in, and `talia auth session revoke <id>`
  signs one out.
- Without `--port` it is 4773, or a free one when that is taken; the link has the real one, and
  `ssh -L` needs it too. A browser is signed in per port.
- Only the machine itself can reach talia. `--tailscale-serve` (also of `service install`, and in the
  desktop app Settings > Sharing & access > Tailscale HTTPS) publishes it for everyone on your tailnet as
  `https://<machine>.<tailnet>.ts.net` and takes that down when it stops; add
  `--tailscale-serve-port 8443` if T3 Code has the usual port. `talia serve` prints the link with
  that address, and in the app Settings > Connections makes links with it. A route on that port
  that leads to a program which is not listening just then is replaced, with a warning in the
  log: give talia a port of its own if another app uses that one. Where Tailscale Funnel is on for the
  port nothing is published, since talia would be open to the whole internet. (Tried with a scripted
  `tailscale`, not with Tailscale itself.)
- With talia already running, `talia pair --tailscale` publishes it the same way and prints a
  link with that address. That route stays when the command and talia have ended, and then leads
  to whatever takes talia's port: `tailscale serve --https=443 --set-path=/ off` removes it.
- On a machine that is linked to Talia Connect, `talia pair --connect` prints a link and a QR code
  with its Talia Connect address, for a device that is not at home. Whoever has that link gets in
  once, from anywhere, until it is used or expires, and "Require approval for new devices" does not
  ask for it.
- `--lan` listens on every address and closes every connection that is not from this
  machine, a local network or the tailnet; `--host <address>` listens on one address and
  filters nothing. Both are plain HTTP: use them on a network you trust. The filter sees
  who connects, not where they came from: behind a router, proxy or tunnel that hands the
  connection on, sign-in is what keeps others out.
- On a machine that is linked to Talia Connect, "Local network access" in the app's
  settings (Sharing & access) opens the port on every private network that the machine is
  in, Tailscale and a company VPN too, and on each that it joins later, for the devices of
  that account alone; they then connect without the tunnel. It is off at first, and there
  for a server that was started without `--lan` and `--host`. It is plain HTTP too, so the
  app asks each device's person before it goes there. It ends when the machine leaves the
  account.
- A proxy of your own that speaks https in front of talia has to hand on the `Host` the client
  used and send `X-Forwarded-Proto: https`, or pairing a device is refused.
- **A Cloudflare tunnel of your own**, for anywhere: make one at Cloudflare that leads
  `https://<host>` to `http://127.0.0.1:4773` and nothing else, put its run token in a file, and run
  `talia tunnel setup --token-file <file> --address https://<host>` once. `talia tunnel status`
  says how it is, and `talia tunnel remove` ends it. talia needs a pairing link there too.
  Or let talia make tunnel and DNS record: `talia tunnel setup --domain example.org --api-token-file
  <file>` (Account > Cloudflare Tunnel > Edit, Zone > DNS > Edit).
  An assistant outside, such as claude.ai or ChatGPT, connects to `https://<host>/mcp` through it. It
  shows you a page of talia, where you choose what it may do and enter a pairing code.
  Approve only a sign-in that you have just started yourself: anybody can send you such a link, under
  any name. When you type a code, the page has "Auto" chosen: the assistant can start agents here that
  do routine things without asking you. Choose less if you want less. Revoking its access later shuts it out, but the threads
  it already started go on: stop those yourself.
- **Guest links** show one thread to somebody without an account for 24 hours, over
  that tunnel or, on a machine that is linked to Talia Connect, over that one:
  switch them on in Settings > Labs, then "Share with guest" in a thread. What a guest writes waits for you.
  A guest sees the thread as you do, only not the text of file changes: also what every tool was given
  and what every command printed, with any password or key in it, and the full paths on this machine.

## Downloads

A release on GitHub holds talia for those who do not build it. A Linux file is unpacked with
`tar -xzf <file>`; its folder's README says how to start it. With `SHA256SUMS` beside the file,
`sha256sum -c SHA256SUMS --ignore-missing` checks it (on a Mac: `shasum -a 256 -c` in its place).
`scripts/install .` in the unpacked folder puts that version into `~/.local/share/talia-app`, as
[Updating](#updating) describes; it needs `python3`.

**One line for a new computer** (Linux on x64 or arm64, a Mac with Apple silicon):

    curl -fsSL https://app.talialabs.dev/get | sh

The address leads to [`scripts/get`](../scripts/get) in `main` on GitHub, which you can read first: save it
in place of `| sh` (`-o get`), look, then `sh get`. It fetches the newest release over https, checks it against the release's
`SHA256SUMS`, unpacks it into a folder of its own, runs that package's `scripts/install`, removes the
folder and says how to start talia. It also makes the command `talia` in `~/.local/bin`, as `talia install`
does: a file of yours at that place stays, and when the folder is not on your `PATH` it prints the line that
adds it. After that `talia serve`, `talia service install` and `talia connect` work as they are written. It needs `curl`, `tar`, `python3` (3.9 or newer) and `sha256sum` or
`shasum`; talia itself needs `git` and a signed-in agent. It uses no `sudo`, changes nothing outside your
home and no file of your shell. `| sh -s -- --channel nightly` takes the newest nightly,
`| sh -s -- --version 0.2.4` one release. Where talia is installed already it changes nothing: there
`talia update` is the way.

## The Mac app

The download `talia-mac-app-arm64.dmg` is a window onto a talia server, with one inside. Open it and
drag talia to Applications. The `.zip` of the release holds the same app, for the app's own updates.

It is not signed, unless the notes of its release say so. To open one that is not the first time:

    xattr -dr com.apple.quarantine /Applications/talia.app
    open /Applications/talia.app

A signed app fetches a newer version by itself and restarts into it when you press. When the
new version shows no window, the one before comes back by itself. An app that is not signed only says that there is a
newer version. `TALIA_DISABLE_AUTO_UPDATE=1` in its environment turns both off.

**New versions out of a folder**, for whoever builds talia. While it runs, a signed app also looks into
`~/talia-signed`, every ten seconds. Every version there is a folder of its name with the zip, its
`SHA256SUMS` and `new.txt`, one line of what is new; `native/scripts/put-version` puts it there, and
`native/scripts/check-version` says beforehand whether the app would take it. A newer
one passes the same checks as a download, then the app says so with that line, and "Restart to update"
goes on in it with the same threads, tabs, drafts and windows. One that would leave a connected server or
your data behind is not installed, and the app says why. Another
folder: its path in `versions-folder` in
`~/Library/Application Support/talia desktop`, or `TALIA_VERSIONS`. An empty `versions-folder` turns it off,
and without the folder there is nothing of this.

## Import into a talia that you use already

`talia import` is for a new talia. One that has threads of its own takes in the rest while it runs:

- **T3 Code**: in the app, Settings → Projects → "Import from T3 Code", also at the end of the first start. On the web page ask an agent
  of Claude Code or Codex in a new thread: "Import everything from T3 Code into talia". The agent first says what would
  come, how much disk space it needs meanwhile and how much stays in use. Nothing happens until you say yes to the card in its thread, and what is here is never changed. It can be done again
  later: then only what is new comes. What was said since in a thread that is here already does not come.
- **Claude Code and Codex**: in the app, Settings → Projects → "Import projects and their threads". You choose the sessions.

Keys and sign-ins do not come, unless one is written into a chat, a command, an address or a workflow, or into a variable that
does not look like a key: those come as they are. The agent goes through the missing ones with you afterwards, one at a time.
A key that an earlier import brought stays where it is. Mark its variable as sensitive in Settings, and talia keeps it as a secret.

talia's database from before is kept beside it, as `~/.talia/userdata/statev2.sqlite.before-import-…`, and what came is
written down in `imported-….txt` there.

## After an import

The copy is of one moment. What either app does afterwards the other does not see, except
in what both work with:

- Project folders and worktrees are the same ones, and neither app knows what the other's
  agents do there. **While T3 Code works in a project, give new talia threads in it a new
  worktree**, not the project's own folder and not a worktree that T3 Code uses.
  Go on with an imported thread in one of the two apps, not in both, and do not switch the
  branch of a folder that T3 Code works in: talia warns only of its own agents there.
- "Check out" and "Fix in a thread" on a pull request whose branch has a worktree of T3 Code open
  the thread there, but leave its files as they are and run no setup script. If they are behind
  the pull request, the page says "Checked out, but not confirmed on the latest commit". In a
  project's own folder the branch is switched only when nothing is uncommitted, new files included.
- "Revert files too" is refused in worktrees that came with the import and in all others below
  `~/.t3`, also for new talia threads there: "File restore requires an isolated worktree". It
  would put the whole worktree back to how it was, and with it remove what an agent of T3 Code
  has changed there since. "Revert and keep changes" works, and in new worktrees of talia both do.
- talia removes no worktree that it was given by the import; do that in T3 Code. A yes to "Delete the
  worktree too?" is answered with that. If such a worktree is gone, a message in its thread makes it
  again, in the same place below `~/.t3/worktrees`.
- After that yes, talia removes a worktree of its own unless something would be lost: changes that are
  not committed (also those git was told to ignore), a merge, rebase, cherry-pick, revert or bisect that is
  not finished, commits that are on no branch, another repository inside it, or a program that still
  runs there. The message says which it is. Two of these T3 Code does not look for: commits that were
  made on a detached `HEAD` before a branch was checked out again, which only `git reflog` in that
  worktree still names, and the rest of a series of picks or reverts. The branch stays. It also removes none in T3 Code's folders for worktrees, with or without an import.
- Settings → Worktrees has rules that remove worktrees by themselves. All are off until you turn one on,
  also after an import. They only ever touch worktrees below `~/.talia/worktrees` or in the folder for
  worktrees that you chose, never one that came with the import, that T3 Code may use or that has
  something to lose. In the folder that you chose they touch only worktrees that talia made, which
  end in `-` and 16 letters and digits; T3 Code also removes those you made there by hand. Settings → Maintenance → "Last run" says of each worktree why it stayed or went.
- The same rules remove the folder of a thread without a project (below `~/.talia/scratch`), but only if
  it is empty or has nothing but `node_modules`. With any file in it the folder is never deleted, also
  when "Keep worktrees with local changes" is set to "Edited tracked files", where T3 Code deletes it
  with its files.
- If talia is killed while a rule removes a worktree, the next cleanup puts the files back that had
  moved, or deletes the rest if all had. If you moved the folder meanwhile, or worked in the files, it
  touches nothing, and "Last run" says where they are. They are in a folder beside it that has
  `.removing-` in its name. A copy that you make of that folder is only files: git does not know it as a
  worktree, and `cp <folder>/*` leaves out `.git`, `.env` and all others that begin with a dot.
- "Create PR" in the git menu asks nothing: it pushes the branch and creates the pull request.
- Claude's sessions, Codex's and Antigravity's conversations: the first message in an imported thread
  goes on in a copy, so both apps can continue the same thread, each its own way. Antigravity's login
  is not copied: sign in again in Settings → Providers first. The folder that Antigravity keeps for
  each conversation (`brain/<id>`: plans, notes, pictures) is copied whole, with whatever the agent
  wrote there, so also a password or key if it wrote one down.
- Turns that ran, queued messages, scheduled tasks, pull request watches and delegated
  tasks go on in T3 Code only. In the copy such a turn ended with "Server restarted"; in a
  thread with a damaged record it says "cancelled".
- Switched off in the copy, and named by the import, so that not both apps do it. Switch it off in
  T3 Code before you switch it on here:
  - "Automatically pull" of each project: Settings → Source control, for all or for the project you
    choose there.
  - Scheduled tasks: Settings → Scheduled tasks.
  - The webhooks of scheduled tasks: edit the task there, enter its secret if it had one, and save. It
    gets a new address, and whoever calls it needs that one.

- Issue trackers (Linear, Jira): their keys are not copied. Enter each again under
  Settings → Source control → Issue trackers; the import names them. Added accounts and which project
  reads what are kept, so the projects list their issues as soon as the key is in.

`--from` and `--to` name other folders than `~/.t3` and `~/.talia`.

## More about the server

- `scripts/package.sh` takes `--web <directory>` to pack another built web app than
  upstream's, and a folder to put the package in (not an installed one). It refuses
  uncommitted changes. To check a package before using it,
  `scripts/acceptance [folder]` walks through its web app in a headless browser, on a
  temporary home and data: with a scripted agent, then on a home that `talia import`
  took from upstream's server, then with the real `claude`.
- Data is in `~/.talia` (`--base-dir` names another folder; `~/.t3` is refused). The server neither reads nor
  writes `~/.t3`; what is below it that imported threads work in, such as worktrees, is used
  where it is.
- `talia` without `serve` also opens a browser and makes a project of the folder it is
  started in.
- `talia methods` lists which of the web app's calls are built, answered by a placeholder or
  missing (`--missing`, `--placeholder`).
- On Linux with systemd, the agents, the terminals and the preview's browser together get a limit on their
  memory (all but 4 GB, on a small machine three quarters), and all that an agent started is ended with it.
  `TALIA_AGENT_SCOPES=0` in the server's environment turns that off; for the service that is a line in
  `~/.talia/service.env` and a `service restart`. Without systemd or a user session (no `XDG_RUNTIME_DIR`), with
  cgroups v1, in a container without them or when `systemd-run` fails, agents start as without it, and the log
  says why in one line ("Agent scopes are off"). One thing makes a group all the same: the update of the OpenCode 2
  service gives the new service one of its own, so that it stays when talia ends.
  The limit is for the agents of all your talia servers together, so near it a small agent is slowed like a large
  one, as with upstream. After a crash of the server its agents go on until the next start, which ends them; they
  stay if that start has scopes off. For a server that you started by hand, without lingering, they end with your
  last session. It was tried on two machines with Ubuntu 24.04 (systemd 255): `docs/design/agent-scopes-trial.md` says what
  was seen, and how to try and undo it yourself. A Chrome that an agent or you start from a terminal moves itself out
  of all this (it asks systemd for a group of its own), so the limit does not hold for it.
  A container of an agent that reaches a memory limit of its own then ends that whole agent.
  In terminals you notice this: a program that is killed because memory ran out takes its whole terminal
  with it, the shell and everything else in it (other terminals go on). Terminals, agents and the browser
  give way to your other programs when the processor or the disk is busy (weight 10 instead of 100) and
  share a limit of 25 % of the machine's tasks (processes and threads). On a machine with swap they are slowed
  down once together they have used all memory but 6 GB, on one with less than 12 GB half of it.
  Exported bash functions, and other variables whose names a shell does not allow, do not reach them where
  `/bin/sh` is `dash`, as on Debian and Ubuntu.
- `talia --help` lists the other options.
- From a terminal or a script: `talia thread list|start|send|show|configure`, while talia runs
  (`talia thread start . "fix the test" --wait`), and `talia project add|remove|rename`, also
  while it does not. `talia browser open <url>` in a thread's terminal opens the page in the
  thread's browser, else in the machine's. `talia trace summary` says where the server's time goes.
  `talia theme set <id or file>|show|clear` picks the theme of everyone who opens this talia, and
  `talia mcp url` prints the address you give an outside agent: with Talia Connect on, the one that
  Claude and ChatGPT reach from the internet, else the one for agents on this machine.
  `talia feedback --kind … --subject … --expected … --actual …` and `talia feedback list` keep
  and show reports about talia on this machine; nothing is sent.
  `talia usage limits`, `tokens` and `cost` print JSON; `talia doctor` says what to repair in the
  data folder, and `--fix` does it while talia is stopped. `talia environment link <address>
  --pairing-code <code>` (the code from `talia pair` there), `list` and `unlink <id>` manage the
  machines agents here may work in; `--from <file>` links several.

## What agents get

Agents run as you: talia starts the installed `claude` with your login, settings,
hooks, plugins and MCP servers, and by default a thread has full access. It was tried with the
real `claude` and a made-up setup of that kind (`docs/design/first-morning.md`).
Settings > Providers changes a Claude account or signs it out, by `claude auth login` and
`claude auth logout`: that is the login your terminal uses too. The same holds for Codex, whose
own `codex app-server` signs in and out. Antigravity signs in and out there too, with the
code that Google's page shows, and so do agents from the ACP Registry, except in ways that need
a terminal. OpenCode and Kiro sign in only in a terminal.

They also get the environment of the shell that started talia, as with upstream's server (as a
service: [what it sees](#as-a-service)). What is set there counts, above all these:

- `CLAUDE_CONFIG_DIR`: the default Claude account uses the login and settings of that
  folder instead of `~/.claude`, unless the account has a folder in talia's settings.
- `ANTHROPIC_API_KEY` and other variables that `claude` reads itself, and `PATH`, which
  decides which `claude`, `git` and `gh` are run.

A shell inside another agent's session often has such variables set. To start without
them:

    env -i HOME="$HOME" PATH="$PATH" TERM="$TERM" LANG="$LANG" SHELL="$SHELL" \
      ~/.local/share/talia-app/talia serve ~/some/project

Nothing starts by itself unless you ran `talia service install`. To remove talia, run
`~/.local/share/talia-app/talia uninstall` ([below](#as-a-service)), which keeps your data. `~/.talia` holds the
worktrees that talia made: before you delete it, save what is not committed and pushed in them. (`~/.local/share/talia`
holds the Node installs of the development tools.)

## Where talia does it differently

- **Saving a file** (`projects.writeFile`) takes one more field from a client, `expected`: the SHA-256
  in hex of the contents as it last read them. If the file has changed since or is gone, nothing is
  written and the answer is a `ProjectFileChangedError`. The web app does not send it and saves as in
  T3 Code; the native editor, which saves by itself, is to use it so that it does not overwrite what an
  agent wrote meanwhile.
- **Pull automatically** leaves a checkout alone where upstream would move it: while a run works
  there, while a merge, a rebase or `git am` is not finished, when the last fetch failed, and when
  a new commit would overwrite a file that git ignores there, such as a local `.env`. It
  fast-forwards to what was just fetched (`git merge --ff-only`) and does not run `git pull`, so
  it puts no changes aside and asks no remote a second time; with automatic fetching off it moves
  only to what you fetched yourself.
- **A tracked folder that is a link lying where the agent may write** (in its own folder, in the folder
  of its task or in another tracked folder) is not granted to it: the agent has to ask before it writes
  where the link leads, also when you made the link. Upstream grants whatever it leads to. A link of yours
  to a folder inside another tracked one is not granted under its own name either, so some agents ask
  there; and a link that an agent of another project made is followed.
- **An undo that puts files back** takes your edits of files that git tracks back too: that is what it
  is for. When it had to make the thread's worktree again and other files were in the way, such as
  an `.env` or new files, it does not delete what may be the only copy. The thread then says where
  it is: a folder `.replaced-<name>-…` beside the worktree, with your files in `kept`, `changed` or
  `folder`. Nothing deletes it by itself, so do that when you have looked. In `changed`, git's file is called `.git-was`, so git does not work there.
  Commits made there without a branch are kept in the repository under `refs/talia/undo/`.
  Later ones of the same folder are beside them, with `-2`, `-3` at the end of the name.
  Close editors and dev servers that still run in the old folder: what one of them writes there
  after the undo is normally kept too, but an edit can be lost without a word if the computer's
  clock was set back meanwhile, or if the program writes through a memory-mapped file.
  If you moved or deleted that folder before talia had saved those commits, no turn starts in the
  worktree, and the message says how to go on.
  With a git older than 2.31, if the project folder is a link into a subfolder of its repository,
  talia cannot make the worktree again while a `.replaced-…` folder with `changed` in it is beside
  it. Nothing is lost, and a newer git solves it.
- **The project's layout command** (`worktreeLayout.create` in `t3.json`) runs again when part of a
  task's folder is gone, as in T3 Code, but not while the rest of the folder holds work that is
  saved nowhere else, or a checkout that you locked: a command that begins with an empty folder
  would delete it. What is gone then comes back as plain checkouts.
- **What the server says of itself** has one thing more: it was installed as `talia`
  (`capabilities.serverInstallation`), so talia's own apps do not offer `npx t3@…` as its update,
  with its release and whether it can update itself.
  Apps of T3 Code do not know that kind and read it as nothing said. One that is newer than the
  version talia names still offers that command, which would install T3 Code beside talia: do not
  run it, and update talia as [Updating](#updating) says. The web app that talia serves has the
  version talia names and offers nothing, until a newer talia is ready to install.
- **Rebase stack** stops at a pull request whose rebase would lose or undo some of its changes: a
  commit that brings back what a lower one had taken back, or a change made while merging.
- **Rebase stack** goes to GitHub itself where your git configuration sends its addresses elsewhere
  (`insteadOf`), and does nothing when that cannot be switched off.
- **Rebase stack** refuses a stack with a pull request from the default branch, or from the branch
  the stack is based on: it would overwrite that branch.
- **Rebase stack** runs none of your git hooks.

## What does not work yet

- **Codex accounts added with "add account"** run on a Codex that talia installs, or on yours if it
  is new enough. That has not been tried with a real account yet. The import does not copy their
  login and names them: sign in again in Settings → Providers. Accounts that `codex` itself holds
  need nothing.
- **Grok Build and other built-in agents** not named at the top do not run. OpenCode 2
  was tried only against a scripted server.
- **MCP apps** show as a widget in Claude's threads only; in Codex's as the tool's text.
- **GitHub sign-in in the app** is offered only when `T3CODE_FEATURE_FLAGS` names a
  `github_app_client_id`; otherwise run `gh auth login` in a terminal. There is no button that
  updates an agent.
- **Usage** counts Claude's, Codex's and Pi's transcripts, no other agent's. The limits beside
  threads show Claude only.
- **Workflows** (Settings → Labs, Node 22.18 or newer) start only by a webhook or `t3_workflow`,
  and one that waits, asks or runs an agent fails with "not built". `t3_workflow` is for MCP
  clients from outside talia; agents in threads do not get it.
- **Pull requests** can do the most on GitHub. On GitLab the git menu opens a merge request, and its
  pages read and act on it; on Bitbucket the pages read and write; on Azure DevOps they read, open one
  and act on it; on Forgejo and Gitea they read and change labels. Issues also come from GitLab, Jira
  and Linear.
- A **title, commit message or branch name** of a Codex, Antigravity or OpenCode thread is
  written by Claude.
- **Going back to an earlier turn** puts back the repositories of a task folder too, all of
  them or none. In a plain project with several repositories only the thread's own folder goes
  back, and the app names each other one that the turns changed ("Some repositories were not
  rewound"), as in T3 Code. A repository that none of the undone turns changed keeps what you
  did in it since; T3 Code can take that back too. While files go back, a branch switch, pull
  or commit in the folder waits. If you save a file in your editor just then, nothing goes back
  and the app names the file. If talia was stopped in the middle and you changed files since,
  it does not go on by itself but says which: go back once more if you want to.
- **Feedback reports** about talia stay on this machine: nothing is sent.

## New since the first version

- **An agent elsewhere** (Claude or Codex in a terminal of its own, or on another machine) can
  use talia's threads: `claude mcp add --transport http talia <address>/mcp`, then sign in from
  `/mcp` in Claude. The browser asks what it may do; a browser signed in to talia approves with
  one click. Settings → Sharing & access lists it and ends its access. It signs in again after
  thirty days.
- **Old sessions** of Claude, Codex and Pi from the last 30 days in a project's folder can be
  brought in as threads ("Find my projects").
- **Agents from the ACP Registry** are searched for and installed under "Add provider".
- **Claude Code, Codex and Antigravity** can be installed from the settings, by their makers'
  scripts.
- **Publishing** a project makes a repository on GitHub or GitLab and pushes to it.
- **Task folders:** in a project with several repositories, a worktree holds a checkout of each.
- **The browser preview** is a tab beside the thread with a browser that runs on talia's machine
  and is downloaded at first use; you and the agent share it. On a Linux that blocks Chrome's
  sandbox or lacks its libraries, `talia browser setup` says what to run as root. **Claude in Chrome** is on in a
  thread with browser tools when a browser of yours on that machine has the extension.
- **MCP servers that want a sign-in** can be signed in to from the settings or from a thread;
  turn on Settings → Labs → MCP gateway so that agents get them.
- **Dictation and reading aloud** work with your own key (dictation: OpenAI, xAI, OpenRouter or
  ElevenLabs; reading: the last three). OpenRouter can be signed in to instead.
- **Dictation and reading aloud on talia's machine** need no key: install Node.js 22 or newer there
  (or set `TALIA_NODE` to it) and download a model in the voice settings. Recordings in M4A, as
  phones make them, need `ffmpeg` there too. Reading aloud there has not been tried with a real
  model yet.
- **Webhooks** of scheduled tasks and workflows have the address you opened talia on, so a
  sender elsewhere has to be able to reach it. With Talia Connect a scheduled task shows a lasting
  address at the account service instead, which any sender can reach. It can keep requests for up
  to a day while the machine is off (Settings, with Talia Connect).
- **Devices:** the panel lists, starts and shows phones and simulators, and agents have tools to
  open one and take screenshots.
- **Agents** can open, review and merge GitHub pull requests, watch one (the thread is woken by
  news), re-run its checks, work with issues, and publish a theme.
- **Attached documents** (docx, xlsx, pptx, odt, ods, odp, rtf) are given to the agent as text.
- **Triage an issue** collects what an agent needs to look into a bug of talia and gets talia's
  source.

**Tried only against stand-ins**, never the real thing: the sign-in of Antigravity, OpenCode,
Kiro, the installs by their makers' scripts, publishing and GitHub sign-in, pull requests and
issues for agents, watching, dictation and reading aloud, the OpenRouter sign-in, webhooks from
outside this machine, devices, and Triage's download of the source. From the ACP Registry, no
binary download from the real registry was tried.

The rest is in `docs/design/as-built/`. The server names each call that nobody answers yet in
its output (`methods: missing …`), and `talia methods --missing` lists them.
