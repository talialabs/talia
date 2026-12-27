# talia-cli: the commands for a terminal and scripts

Upstream's `apps/server/src/cli/`. `talia-server` gives it the clock, the data folder and, for
`project` without a server, the features in its own process (`talia-server/src/offline.rs`).

## What exists

- `thread list, start, send, show, configure`: an MCP client of the running server, as
  upstream's. Exit 2 when the thread waits for an answer, 130 or 129 after a signal.
- `workflow start, list, show, resume, cancel, signal, withdraw, questions, hooks, store`:
  an MCP client of the server's `t3_workflow`, in the same session as `thread`. `signal`
  names its answer after the calling thread. **`signal` and `withdraw` are refused by the
  server's tool ("not built on this server yet")**, though `talia-workflows/src/signals.rs`
  has both: the tool and the kernel's `WorkflowRuns` still need to call it.
  In the text output, what a workflow or an agent wrote goes through `access_text::plain`
  (JSON keeps its value: DEL and C1 are escaped); upstream prints it as it is. No flag of
  `workflow` may be given twice, as upstream's. A refusal that names upstream's folder on the
  wire (`~/.t3`) is printed with talia's.
- `project add, remove, rename`: the server's `/api/projects`, or with no server the same routes
  in this process while it holds the data's owner lock. No worker or provider starts then; what a
  removal leaves to do, the next server does. A refusal or failure there is said in words, since
  no server logged it. Data that something else holds: exit 78. A signal while the data is being
  migrated takes effect once that is done.
- `trace summary`: from the server's trace files, with or without a server.
- `--completions <shell>`: upstream's four generators (`completions/`), compared with their
  output for a tree of commands (`tests/oracle/completions.mjs`). The server's own options are
  listed for them in `commands.rs`, and the commands that set up the machine in
  `commands/setup.rs`; tests of `talia-server`, which reads both, hold them together.
- "Did you mean …?" (`meant.rs`) goes by the same list, for the lines that `talia-server` reads:
  the closest name within two letters, as upstream's, but one and in the same line. Upstream
  prints the whole help first.
- `--wizard`: upstream's questions, in upstream's order, but a line each: no menus drawn on the
  terminal, and a choice is answered by its number or word. The command it builds runs in the
  program started again.
- `theme set, clear, show`: the settings file and the themes folder, with or without a server,
  which picks a saved file up. A theme file is published whole or not at all; upstream's lock file
  against a publish of the server at the same moment is not taken, as talia's server takes none.
- `mcp url`: `/mcp` at the machine's Talia Connect address while its tunnel is open
  (`talia_connect::open_address`), else at the running server's own. Upstream also says when that
  tunnel cannot be reached from outside; talia's server does not write that down for commands. A
  link whose tunnel is not open is said, where upstream advises to turn on what is on.
- `usage limits, tokens, cost`: the server's `/ws` (`rpc.rs`). The adding up is compared with
  upstream's functions (`tests/oracle/usage.mjs`).
- `doctor`: a rejected `settings.json`, the database's free space and the one from before 0.1.0.
  Reads and repairs are `talia-store/src/doctor.rs`, which holds all that deletes. Before it
  deletes the old database talia checks more than upstream does (messages written there after
  the move, threads of the new format in it, damage to the current one) and keeps it whenever a
  check cannot be made. talia installs
  no service, so doctor stops none. talia prunes no old events yet (`talia-log.md`), so the repair
  only rewrites the file. In a terminal it asks about each repair; upstream shows one list to pick from.
- `feedback` and `feedback list`: the server's `t3_feedback` and the database. Nothing is sent and
  agents are offered no such tool (`talia-feedback.md`), so unlike upstream's both work whatever the
  Agent feedback setting says, and `--help` says where a report goes.
- `report`, `report list` and `report agents`: talia's own (`talia-reports.md`). They need no server,
  so one that does not start can be reported too.
- `environment name`, `link`, `list`, `unlink` (`links.rs`): the links are `talia-peers`', run on
  the database itself as upstream's commands do: beside a running server, else holding the data's
  owner lock. The id and name they sign in with are `talia_web::environment_beside`'s. Unlike
  upstream's they refuse a data folder that is not there, print what the other machine said of
  itself without its control characters, and on a failure to save say the cause and whether a
  session is left over there.
- `browser open`: `/api/preview/open` of the server, else this machine's `xdg-open` or `open`.
  The opener gets a process group of its own, not a session of its own (that takes `setsid`, and
  so `unsafe` or a helper): a browser it starts survives Ctrl+C and a closed terminal, but not
  what ends the whole session.
- `pair`: a new pairing code for the running server, as QR code, address and app link.
  `--tailscale` first publishes the server with Tailscale Serve (`src/pair/tailscale.rs`, what
  it gives is in its head); no code is made when that fails. The data is opened before, so no
  route is left for a code that cannot be made. Unlike upstream: the route and the command that
  removes it are named on standard error as soon as it is there; no code is made when something
  else answers at the address afterwards, or when the server has stopped and the address says
  nothing; a server with a test session is not published; a route that is on Funnel is said to
  be public. Not proved: that the server that answers is the one of this data folder
  (`userdata/environment-id` is not read). Its `origin` answering twice with the same id is
  what counts, as upstream. No managed policy is read, which upstream asks first. Tried only
  against a scripted `tailscale`.
  The link, the app link, the QR code and the durations of `--ttl` are compared with
  upstream's own code (`tests/upstream/record.sh`).
  `--connect` (`src/pair/connect.rs`, not upstream's) puts the machine's Talia Connect address
  into the link. The address comes from the server's own files (`talia_connect::open_address`):
  the machine is linked, nobody is ending that, and the server that runs says that the tunnel is
  open. Else no code is made. The code is the same as without the flag, but whoever has the link
  can use it from anywhere, and "Require approval for new devices" is only about devices that come
  through the account; the command says both. So it is refused with `--administrative` and with
  `--scope relay:configure`, and with `--tailscale` and `--dev-url`, whose addresses are others.
- `auth pairing create, list, revoke` and `auth session issue, list, revoke`. A code or token is
  printed to standard output; no command takes one as an argument, and the lists have neither.
  A code, not a token, also lies in clear in the server's database until it is used or too old,
  as upstream's does. `revoke` goes through the HTTP API, of the running server or of one in
  this process, so that what the client has open is closed. They work without a server too.
- `triage` (`triage.rs`): `talia-triage`'s session files, then the agent. `claude`, `codex` and
  `agy` are looked for on `PATH` (a relative entry from the folder the command runs in); one is
  taken, several are asked about in a terminal, `--agent` names one. It is started by its absolute
  path in the session folder, with `--model <m>` if given, `--prompt-interactive` for `agy`, and one
  sentence that names the playbook; it inherits the variables and the terminal. A signal ends it
  (TERM, after 3 s KILL). The terminal's settings are saved before and given back after, however
  the agent ended, from the foreground only. The context file names a running server by talia's
  own build (`taliaCommit` in `server-runtime.json`), never by `serverVersion`, which is the web
  app's. No `T3CODE_HOME`, as for every command here. Compared with upstream's command on
  scripted agents (`tests/oracle/triage.mjs`), `--help` and refused lines too.
- A flag's value may not start with `-` unless it is `-` or a negative number (`--model=-x` is
  taken), as upstream's parser has it, for every command.
- `app [folder]` (`app.rs`): asks the desktop app on this machine to open a folder. Compared with
  upstream's command against the same fake app, and with its address function
  (`tests/oracle/app.mjs`). Nothing is written to a process of another user (`peer_cred`).
  **No talia app listens yet**, so today it says it cannot reach one.
- Compared with upstream's own commands: `talia-server/tests/commands/record.mjs`.

## What the desktop app must do for `talia app`

Upstream's `apps/desktop/src/app/DesktopAppActivation.ts` is the reference.

1. Listen on the Unix socket `<tmp>/talia-<uid>/<hash>.sock`: `<tmp>` is `TMPDIR`, `TMP`, `TEMP` or `/tmp`; `<hash>` is the hex of the first 12 bytes of SHA-256 of the absolute path `<base>/userdata` (`<base>/dev` for a development app).
2. A path over 107 bytes (macOS 103) moves the folder to `/tmp/talia-<uid>`. Make the folder this user's own, mode 0700, not a link.
3. Bind a staging name in it, chmod 0600, rename over the address. If the socket goes (macOS: look every second), bind anew and `link`, never replace another's.
4. Read one line of JSON (at most 64 KiB, within 5 s): `{"version":1,"requestId":"…","type":"open-workspace","workspaceRoot":"…","platform":"linux"}` (or `"darwin"`).
5. Focus the window, find or add the project of that folder, open a new thread in it.
6. Answer one line and close: `{"version":1,"requestId":"<the same>","ok":true,"projectId":"…","threadId":"…"}`,
7. or `{"version":1,"requestId":"…","ok":false,"code":"…","message":"…"}`.
8. Codes: `invalid-request`, `renderer-unavailable`, `environment-unavailable`, `platform-mismatch`, `project-create-failed`, `thread-open-failed`, `request-timeout`, `internal-error`.
9. Give up after 15 s with `request-timeout` (the command waits 17 s and takes 64 KiB back).
10. On quit, remove the socket only if it is still the one it bound (same inode).

## How a command gets in

It reads `server-runtime.json`, and asks only a server that holds the owner lock and whose
process lives. It then writes itself a session into that database with the server's signing key
(`talia-auth/src/command_sessions.rs`, what it can do is in its head) and ends it afterwards.

## Missing

- Ctrl+C while `environment link` or `unlink` waits for the other machine ends the command without
  a word, and may leave a session there; it can be revoked in that machine's settings.
- `project`'s other subcommands, and the other
  command groups. WSL's browser.
- Every command looks for a server in `<base>/userdata`, so one run with `--dev-url` and no
  `--base-dir` (data in `<base>/dev`) is not found. `pair` gives a found one's development
  address, and does not publish it with `--tailscale`.
- Where upstream prints a thrown error with its stack, talia prints the message.
- A server that stops between the check and the request: talia says it refused the connection
  and changes nothing, where upstream takes the lock and makes the change itself.

## `browser setup`

Upstream's, on upstream's own made-up machines (`tests/oracle/browser-setup.mjs`), with these
differences:

- As root it lists what it is about to run (and the profile it would write) and asks; upstream
  just does it. No answer is a no, so a script says `yes | sudo talia browser setup`; what is
  typed or piped then does not reach apt or dpkg.
- Root takes programs from `/usr/sbin`, `/usr/bin`, `/sbin` and `/bin` only, by whole path (not
  `/usr/local`, which some machines let a user write), and hands them little of its environment.
- The downloaded browser and `ldd` run with no further groups and in a session of their own
  (`setsid`), as the user the path names: the first part on the way from `/` that is not root's
  (`browser_setup/owner.rs`). Not as the file's owner, which whoever holds a folder on the way can
  change between the question and the start. A folder of root's that others can write is passed
  only when sticky; a way that is all root's is run as root only where root alone can write.
  `fc-match` runs the same way, on the server's data. ACLs are not looked at, and a user's own
  folder that they opened to others counts as theirs.
- A check that could not be made is said, and the host is then not called ready.
- A half-written profile of talia's is written anew, and one that would not load is removed.
- A `t3-chrome-headless-shell` profile T3 Code wrote covers the same files, so it is loaded
  instead of adding talia's.

Never run for real here: tests make up the machine, without root, so that root's further groups
are dropped is by the standard library's word only. Not handled: when T3 Code's setup runs after
talia's, both profiles exist for one program and setup does not say so (remove one of them); and
where programs live elsewhere (NixOS), root finds none, takes fonts for missing and cannot load
the profile.

## Hidden commands of upstream that are not built

- `__claude-history`: upstream's server runs itself with it to call the Claude SDK (fork, read
  messages). talia reads transcripts itself (`talia-claude-cli`); nothing a person sees needs it.
- `__ssh-helper`: upstream's desktop, over SSH, runs a script that downloads its own `t3`, or
  takes a `t3` on `PATH` only if `--version` says exactly its version. It never calls talia, and
  talia's app under `native/` starts no server over SSH.

## What surprised

- Upstream's commands are not a client of an API of their own: `thread` speaks MCP, and they
  make their own session in the database.
- A test session (`TALIA_TEST_SESSION`) has no linked sessions, so `/mcp` refuses a command:
  the command tests sign in for real.
