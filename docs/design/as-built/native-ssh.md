# Native app: machines (spreading new threads, SSH)

## New threads spread by load

The rule is the web app's (`load-balancing.ts`, `useDraftEnvironmentRouting.ts`):
`client/src/spread.rs`, held against upstream's own code (`client/tests/upstream/spread.mjs`).
State and moving: `app/src/app/spread.rs`. Views: `spread_view.rs`.

- A new thread whose project (grouped by repository) is on two paired servers or more has
  "Run on" in its strip: the machines, and "Auto balance" when load balancing is on.
- Load balancing and each machine's preference are on Settings, "Linked machines" (the web
  app's "Environments" page is not built here). Kept in `balancing.json` beside the sessions.
- Each server has a screen of its own, so a new thread that moves takes its words, pictures,
  files, mode and base branch to the other screen; files are uploaded again there.
- A send asks the loads anew, waits for them (5 s at most) and for the destination's branches.
  Words changed meanwhile are not sent.

Differs from the web app, or is missing:

- A thread stays on its machine also for what else only that machine has: terminal and review
  chips, a checked-out pull request, several models. The web app's routing by attached threads
  of other machines has no counterpart: drafts here cannot attach one.
- A screen moves only while the new thread is on it.
- A thread without a project has no "Run on"; the web app lets it move to a machine's scratch
  folder.
- No "primary" or pinned machine: the list is by name.
- A base branch carried over is not looked up on the destination beyond what its list holds.

## Machines reached over SSH

Upstream: `packages/ssh`, the desktop's `sshEnvironment.ts` and the web's "Add environment".
Client: `client/src/ssh.rs` (targets, `ssh.json`), `ssh/hosts.rs` (suggestions from
`~/.ssh/config` and `known_hosts`, held against upstream's code by `tests/upstream/ssh.mjs`),
`ssh/link.rs` and `ssh/remote.sh` (the connection). App: `app/src/app/ssh.rs`, `ssh_view.rs`.

What gives access, and how it is kept in:

- The system's `ssh`, one master connection; everything else goes over it and cannot sign in by
  itself (`BatchMode`, `ProxyCommand=false`). An unknown host key is asked about
  (`StrictHostKeyChecking=ask`), or refused where `ssh -G` says the person's settings say `yes`.
- `ssh -G` has 20 seconds and ends with Cancel. Where it fails or takes longer, an unknown key is
  asked about, also where the settings say `yes`.
- A question behind another one uses up none of its three minutes. Each has its own field; one
  the person asked for comes before one that is aside, and the next after an answer is aside.
- For 5 seconds after a shown question ends by itself the next takes no keys, and a "Trust"
  button does nothing for its first half second.
- Where the other machine's `ps` cannot say what the recorded process is, removal leaves it and
  its record, and says so.
- Nothing is waited for longer than three minutes (`Options::patience`): the sign-in without a
  word, a question, a command there. A question's script ends when `ssh` or the app does.
- Questions come through `SSH_ASKPASS`: a script in a folder of mode 0700; the answer goes
  through a pipe there. No answer is stored, logged or on a command line. `ssh` also leaves the
  script a second end of the pipe it reads the answer from, under a higher number: the script
  closes those first, or a guard left behind keeps `ssh` waiting.
- An unknown host is shown with `ssh`'s own words and trusted by its button only, not by Return.
- A connection that ends by itself is signed in again at once, so its questions come up again (no
  answer is kept); the server there and the address the screen connects to stay. Where somebody
  is typing in a field then, the question is shown aside and takes no keys until clicked.
- One connection is made for each machine at once, so a question that waits holds up no other.
- There the server listens on `127.0.0.1` with the person's own umask; this app's folder and log
  (cut when over 1 MiB) are private. A process number is signalled only while its command line
  is still that of this server.
- A name starting with `-` or with blanks is refused. Nothing the other machine prints becomes
  part of a command; the port and the code are checked for their shape.
- The app listens on `127.0.0.1` itself and runs `ssh -W` for each connection.
- The sign-in is saved under `http://<hash>.ssh.invalid`, which resolves to nothing. The screen
  connects to the door, which keeps its address while the app runs.
- The server there is `talia serve --base-dir ~/.talia`, reused when one runs. Removing the
  machine stops it when this app started it; where the app is not signed in then, or stopping
  fails, the person is told that it may still run. Pairing the same server by its own address
  ends the connection only.

### An update of the server there

Two ways, and the first one is only for a server that says "not as its background service" and refuses, as all from before
`by_hand.rs` in talia-service do (the app goes by the sentence, not by the version):

- `remote.sh update <id> <release>`: the machine runs its installed `talia update`, detached from the connection, and then
  the version that this has installed: `talia service take-over`, which looks at everything again (talia-service.md).
  Asked again with the same id it begins nothing new, so an answer that was lost costs nothing. The app gives up after three minutes
  without one. `remote.sh look` says how it is; the new server says so itself, too.
- A newer server is asked as any other (`server.updateServer`), and replaces itself.

Kept to: only the server of this app's own record (`server.pid`, the command line) and of `talia-apps`; not where the background
service is installed as well; not on a machine with a managed policy, which the old version cannot read (its `talia update`
does not look at it). The release and the id are checked for their letters before they are words of a command.

While a program there replaces the server (`self-update.pid`), no mode of the script starts one: it waits up to 100 seconds
and then says `talia-updating`, and the app keeps the sign-in and asks again. That program is known by its number and its words, from
`ps` or, where that says nothing, `/proc`; a server is stopped only on the word of `ps`. The new server takes the port of the one before; only when another program has got
that meanwhile it has another, so while one is away for its update the app asks for the port every few seconds and leads the door there.

When that program was killed and no server runs, the script has the rest done before it starts one: `talia service finish-left`
(talia-service.md).

A machine whose way over SSH stands behind another one is not signed in to over SSH; such an old server there keeps
its "started by hand".

Differs from the web app, or is missing:

- Upstream's desktop puts its own version on the machine at each connection (`REMOTE_LAUNCH_SCRIPT` in `packages/ssh`), without a
  press, and restarts a server that is older. Here only a press does it, the machine fetches the release itself, and it
  goes back when that does not start.
- talia has to be installed on the other machine (on `PATH` or in `~/.local/share/talia-app`):
  upstream downloads its CLI there, and talia has no published release to download.
- No `ssh -G` lookup: the machine is known by what was typed.
- A connection that was given up or failed is tried again only by "Connect" in the list of
  environments, not by itself.
- The server stays running there when the app quits, and when an added machine is declined
  because it would take a saved server's place.
- Tried only with a scripted `ssh` and with an `sshd` of the tests' own on `127.0.0.1`; never
  over a network, and not on a real Mac by hand.
