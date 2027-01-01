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
  closes those first, or a guard left behind keeps `ssh` waiting. It also waits for the guard that it has killed: one
  that had no processor yet holds the pipe until it has ended. Bash (a Mac's `sh`) writes "Killed" when it sees
  that end, which can be before the `wait`: one redirection goes round the `kill` and the `wait`.
- That script has no `trap`: `ssh` ends it by a signal after the touch of a security key and waits
  for it, and a signal in the instant before `read` waits is taken by the shell without its trap
  ever running. The signal ends the shell; its guard removes the question within a second.
- An unknown host is shown with `ssh`'s own words and trusted by its button only, not by Return.
- A connection that ends by itself is made again (below), so its questions come up again (no
  answer is kept); the server there and the address the screen connects to stay. Where somebody
  is typing then, the question is shown aside and takes no keys until clicked; a terminal, a device
  and a page of the web count as a field (`keyboard_view::is_in_words`). One that the person pressed
  for takes the keyboard from wherever it is, unless something was written since the press, in whatever
  place (`State::keys`: how many keys wrote, never what or where). A paste from a menu and dictation
  are not counted.
- After an answer or "Cancel" the keyboard goes back, and the second of two presses of Return does
  nothing there (`State::gave_back`). A question that ends by itself while its answer is being typed,
  as when the server hangs up, gives it back to nobody: what had it before would show the rest of the
  password, and Return would send it. An element of its own has it until the next press, Tab or
  Escape, or until no key has come for 5 seconds (`State::strays`). Only a key like Tab lets another
  control have it: a key can come before the window is drawn without the question, and a field that is
  switched on again takes the keyboard by itself. When nothing was typed yet, the keyboard goes back at
  once: who begins to type just then writes into what had it before. Holding it back there too would
  swallow the letters of everybody who had not begun to answer.
- A question at the side is no dialog, so nothing gives the keyboard back: after its answer it is
  nowhere, else it would go on to the next control, as the form's "Cancel" (`App::ssh_gives_back`).
- What began the connection of the form is switched off while that is made. The keyboard is nowhere
  then, as it would go on to "Close", and is back when the connection failed (`State::from`), unless
  something was typed meanwhile: that may be a password typed ahead, whose rest would be read there.
  After a half typed answer it is back once the rest is over. Rune does not tell a field that is
  switched off that the keyboard has left it, so `App::ssh_adds_from` notes that in the form itself.
- One connection is made for each machine at once, so a question that waits holds up no other.
- There the server listens on `127.0.0.1` with the person's own umask; this app's folder and log
  (cut when over 1 MiB) are private. A process number is signalled only while its command line
  is still that of this server.
- A name starting with `-` or with blanks is refused. Nothing the other machine prints becomes
  part of a command; the port and the code are checked for their shape.
- The app listens on `127.0.0.1` itself and runs `ssh -W` for each connection.
- The sign-in is saved under `http://<hash>.ssh.invalid`, which resolves to nothing. The screen
  connects to the door, which keeps its address while the app runs.
- What the server tells of its address on Tailscale is used by itself, with a session of its own that ends with this one:
  "Reached over SSH" in `native.md`.
- The server there is `talia serve --base-dir ~/.talia`, reused when one runs. Removing the
  machine stops it when this app started it; where the app is not signed in then, or stopping
  fails, the person is told that it may still run. Pairing the same server by its own address
  ends the connection only.

### Tried again by itself

`app/src/app/ssh/again.rs`, with the client's own steps (`client/src/connection.rs`), so with upstream's waits: 250 ms after a
connection ended, then from 2 to 4 s doubled up to 5 minutes, half of each by chance. A network that is
back and a computer that woke up cut a wait short and begin the waits anew. A try that is under way when the network changes goes on
until 8 seconds after its own start. Then another one takes its place, which is not replaced: until a try ends by itself or gets
there, that happens once. So a slow sign-in gets there within 8 seconds, or on the second try, also one that waits for a key to be
approved outside of the app. Upstream lets every try finish, which for one that hangs are the 10 seconds of `ssh`. One that somebody
pressed for is left alone; one from before a sleep is replaced at once. If it fails by itself, the wait after it is the first one. A look at the window tries at once, too, but not within 30 seconds
of the last try, and the waits go on: "Connection closed by" is counted as the network's, and some servers refuse a sign-in in these words.
Without a network nothing is tried, unless somebody presses.

`client/src/ssh/why.rs` tells failures apart, by `ssh`'s words and its exit code (255 is `ssh`'s own, any other that of what ran
there), a refusal before everything:

| Failure | Again by itself |
| --- | --- |
| no route, name not found, refused, timed out, closed before the sign-in, the server does not answer or is updated | yes |
| not known | only where the last connection since the app started asked nothing |
| cancelled, a question without an answer, sign-in refused, host key, another server there, no talia there | no |
| any, when the try had a question for the person | no: the next one would ask again |

- Upstream takes all but "cancel" for a failure that passes, and asks for the password again each time.
- "Retry now" and "Reconnect" (banner, row, link dialog) and "Connect" make a new connection at once. One that has a question or is
  signed in goes on. One whose `ssh` still runs, but whose server was not reached for 10 seconds, is let go for it.
- SSH behind another way goes on in the same manner until the machine is reached over any. Where it may ask for something (its last
  connection did, or there was none), a wake gives the other ways their time first. A try that nobody pressed for ends, with its question,
  once the machine is reached another way.
- Where SSH is the only way, the banner and the row show how it is with SSH, not with the client, which only sees its door here.
- One notice for each time that a machine goes, not for each try.
- `connections.log` in the app's folder has a line for each end, try and failure: the first eight letters of the server's id, the
  kind and a known reason. No name of a machine, nothing that `ssh` or a person said. It is cut at 512 KiB, one older file stays.
- `ssh` that hangs while it connects holds up no other way: it runs beside the client.
- A network that goes without a word is noticed by `ssh` after 45 to 60 seconds (`ServerAliveInterval` and `ServerAliveCountMax` are
  upstream's). After a sleep or a change of the network the server is asked through the door: without an answer in 5 seconds
  (upstream's) or 10, and with a client that hears nothing either, that `ssh` is ended and another one begun. Upstream does so only
  after a sleep. Not where the last connection had a question for the person, nor during an update. A slow
  line that is full of something else, as a large upload, may keep the answer back for so long, and is then cut off.
- That question is asked once for each wake. When it stays without an answer while the client still counts as connected (up to 15
  seconds after the last word), the answer is kept until the client decides: a sign of its server (`client/signs.rs`: a frame, a
  new connection, also one that is closed) says that the line lives, and its end by silence that the `ssh` is dead, which is then ended at once.
  Also forgotten at the next wake, which asks again (the client's own clocks may tell of a sleep before the system does), when the
  client is started anew, without a network, during an update, and when another way carries the
  machine. A server that is held up for so long that it answers neither the question nor the client is taken for a dead line, as upstream does.
  So is a line that a file fills for so long: only a long message on the socket itself keeps the client from calling silence an end, and files go
  beside it.
- A try that is not replaced (above) may be on the route of before, and stay there until `ssh` gives up after 10 seconds. "Retry now"
  replaces it at once.
- `ConnectTimeout` is 10 seconds as upstream's, and counts until the server's first line: no question for the machine itself. Behind a
  `ProxyJump` or `ProxyCommand` that line comes only when the machine on the way has let one in, so a question for that one counts,
  and `ssh` ends with "timed out" under the hands of who answers. There it is 20 seconds; upstream has 10 there, too. Tried with
  OpenSSH 9.6, and the same in the source of 8.2 to 10.0.
- What a last connection asked is forgotten with the app: after a start an unknown failure is final until a press, as without a network
  behind a `ProxyCommand`.
- A server that is not reached for 5 seconds while its `ssh` runs: the machine is asked over that connection, with no new sign-in
  (`remote.sh revive`, `app/ssh/revive.rs`), what became of it.
  - It crashed, and this app had started it (`server.pid` names the process of the record): it is started again. A server takes
    `server-runtime.json` away when it is stopped, by a signal too; one that crashed, was killed or lost its power cannot. A process
    number that another program has by now counts as gone.
  - There is no record, or its log has `stopping` or `asked to stop twice` after its last `listening on`: it ended in order, as when somebody
    stops it (or when it lost its data to another one). That is said, and only a press starts it. `stopping` counts only after `ready on`:
    a start that fails before says it too, and the record is still the one of the server that crashed. Such a start logs its error after
    `stopped`, and one that somebody stopped before it was ready logs none: that one stays stopped. Not to be told where the stop came before `listening on`.
    Only lines of `talia_server::run` count: a server that is well says of an agent that "it is stopped". With a log level that leaves these lines out, a server that was killed while it stopped counts as crashed.
    So does one that a person ended with `kill -9`.
  - Another app started it, or nothing sure can be told: the same.
  - All of these are said, and count, only with the second such answer in a row, 10 seconds later: a service or the other app may be starting it.
    A press is kept until then, and also while a start runs, which it says. Without a network it says that nothing can be asked now. It counts for
    five minutes, from the press or from the last question that was begun for it, and does not run out during one; after that, and when a question over SSH has no answer in time, a notice says that nothing came of it, and the next press begins anew. A service
    that needs longer than that may still lose the data to the server that a press starts.
  - A start is named in `starting.pid` until it is ready, also when that takes longer than the 60 seconds that it is waited for. Whoever asks
    meanwhile waits for the same one. The number counts only while its command line is that of this server. A server that is there again is followed to its port.
  - An update is under way: it is waited for.
  - The waits between two starts grow as those above, and begin anew once the server was reached for 30 seconds. The reason is shown.
  - Two servers cannot run beside each other: a second one ends at the lock on the data.
  - Not when the machine is switched off, removed, reached another way, or without a network.
  - Upstream starts a server at each try of its client, also one that was stopped. So does talia still when `ssh` itself had ended, as after a
    restart of the machine: then it is a new connection.
- A program in the `ssh` settings that signs in itself (`ProxyCommand`, an agent that asks) may ask at each try: the app cannot see it.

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
- The server stays running there when the app quits, and when an added machine is declined
  because it would take a saved server's place.
- Tried only with a scripted `ssh` and with an `sshd` of the tests' own on `127.0.0.1`; never
  over a network, and not on a real Mac by hand.
