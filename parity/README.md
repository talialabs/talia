# parity: how much of upstream talia reproduces

`list.tsv` is everything upstream's server serves, with a fixed end. `run` plays
scenarios against upstream and against another server, compares what each did,
and fills in the list's status column.

```sh
scripts/heavy parity/smoke target/debug/<talia binary>        # the first path a server has to carry
scripts/heavy parity/run --priority 1 --against "<command>"   # or --all, or scenario names
scripts/heavy parity/generate                                 # after moving the upstream pin
parity/run --list                                             # the scenarios
```

## Smoke

`parity/smoke <binary>` plays one scenario (`scenarios/00-smoke.mjs`) and prints
every step: sign in with the pairing token, create a project and a thread, send
a message, one tool call by the scripted `claude`, Stop, restart the server,
read the thread again. The binary is started with upstream's arguments,
`serve --port P --host 127.0.0.1 --base-dir D <project>`; for any other command
line use `parity/run 00-smoke --against "<command>"`. It takes the options of
`parity/run`; `--no-write` leaves `list.tsv` alone.

## The list

One row per RPC method, command type, stored event type, HTTP route, MCP tool
and settings key the server acts on: `kind`, `name`, `priority`, `status`,
`defined` and `handled` (in upstream's checkout), `used_by` (screens of the web
app, or client modules when no screen reaches them).

Priority comes from `priority.tsv`: 1 is what it takes to load the UI and hold a
Claude conversation, 2 is daily use, 3 the rest. Change the rules there and
regenerate; do not edit `list.tsv` by hand. Regenerating against the same pin
keeps the statuses, a new pin resets them.

Status: `untested` (no scenario touched it), `pass`, `fail`, `missing` (the
target says it has no such method, answers 404 where upstream does not, or
stores no event of a type upstream stores). A row passes only if every step
that touched it passed. A run updates the rows it exercised; `--all` also resets
the others to `untested`. Against `upstream` itself nothing is written. `--serial` starts the two servers
one after the other, for a busy machine.

## The target

`--against` is a command line, run with `/bin/sh` in the scenario's project
directory, with these placeholders:

| placeholder  | what it is                                  |
| ------------ | ------------------------------------------- |
| `{port}`     | where to listen, on 127.0.0.1               |
| `{base_dir}` | upstream's `--base-dir`: state goes in `{base_dir}/userdata` |
| `{project}`  | a fresh git repository                      |
| `{upstream}` | upstream's checkout                         |

The server has to:

- print a pairing credential on stdout or stderr as upstream does: `Token: X`,
  or a URL ending `#token=X`;
- read `{base_dir}/userdata/settings.json` and keep `statev2.sqlite` beside it,
  in upstream's schema;
- start `claude` from `PATH`;
- stop on SIGTERM.

To be counted `missing` and not `fail`, answer an RPC method you do not have with
a die, `Unknown request tag: <method>` as upstream's server does or `<method> is
not available on this server yet` as talia does, and an HTTP route you do not
have with 404.

Each side gets its own `HOME`, state, project, `TMPDIR` and `PATH`
(`lib/run/sandbox.mjs`). The environment is built from nothing: no
`XDG_RUNTIME_DIR`, no real agent CLIs, and a proxy that refuses every outgoing
request. Both servers are stopped, with everything they started, however the run
ends.

## What is compared

Every step of the scenario: HTTP status, headers, cookies and body; RPC answers
and stream items as the raw JSON on the wire (upstream's client also decodes
them, and a decode error is part of the record). After the servers stop: every
database table, events by type, by command and in order, `settings.json` and
`keybindings.json`, the project's git state, and what the fake `claude` was sent
(arguments, prompts, control requests).

Ids, times, ports and paths are mapped, not dropped: the two sides must use
their ids in the same places, and a time is compared by how far from the run it
lies. What is not compared at all is in `ignored.tsv`, one reason per line.

`--dump <directory>` writes both sides' records as JSON, `--verbose` prints
every step, `--keep` leaves the sandboxes and the server logs.

`known.tsv` names the steps that fail because talia does not serve something
yet. With `--known` (as on CI) they do not fail their scenario, so that the run
fails only on something new; a listed step that passes again is named.

## Adding a scenario

A file `scenarios/NN-name.mjs`:

```js
export default {
  title: "what it shows",
  priority: 2,
  covers: ["setting:worktreesDirectory"], // rows no step names by itself
  async run(t) {
    await t.connect();
    await t.call("label", "vcs.listRefs", { cwd: t.project });
  },
};
```

A step's label names it in the output and must say the same thing on both sides.
RPC methods, command types, HTTP routes and event types are attributed to their
rows by themselves; settings keys and MCP tools need `covers`.

| on `t`                                     |                                                     |
| ------------------------------------------ | --------------------------------------------------- |
| `connect(label?)`                          | sign in if needed, open the socket                  |
| `call(label, method, payload)`             | a unary RPC; the payload is the wire JSON           |
| `subscribe(label, method, payload)`        | then `waitFor(item => ..., what)` and `close()`; with `{ recorded: false }` it is only watched |
| `dispatch(label, command)`                 | `orchestration.dispatchCommand`                     |
| `mutateProject(label, mutation)`           | `projects.mutate`                                   |
| `http(label, {method, path, body, headers, auth})` | with the session cookie unless `auth: false` |
| `record(label, value)`                     | a comparison point of your own                      |
| `id(name)`, `now()`, `project`, `model`    | the same ids and folder layout on both sides        |
| `claudeReceived(match)`, `releaseClaude()` | wait for, and unblock, the fake CLI                 |
| `codexReceived(match)`, `releaseCodex()`   | the same for the scripted `codex`                   |
| `events({path, headers})`                  | server-sent events: `items`, `waitFor()`, `close()`; the scenario records what matters |
| `restart()`                                | stop the server and start it on the same state      |

Payloads and flows the web app uses are in `scenarios/shared/flows.mjs`. The fake
CLI (`fake-claude/claude.mjs`) does what a word in the prompt says: `PARITY
HOLD`, `TOOL`, `WRITE`, `PLAN`, `COMPACT`, `DEAF`, `WAIT`, `PARAGRAPHS`, `/compact`, or a plain two-line reply.

Run a new scenario against `upstream` several times before trusting it. Upstream
records some things in whichever order they happen to finish, so wait for what a
user would see (the approval card, not the request behind it) before the next
step; `t.settle()` is for when nothing announces the end.

A scenario with `codex: true` gets `fake-codex/codex.mjs` as its `codex`, and
`t.model` is a Codex model. The words are `PARITY RUN`, `ITEMS`, `PLAN`, `HOLD`,
`STEER`, `ASK`, `QUESTION`, `FAIL` and `WAIT`. What the server asked Codex is
compared too.

Where upstream writes a ref of the project only if it is quick enough, the
scenario names how the ref's name ends, with the reason, in `racingRefs`.

Where the server asks Codex two questions by itself at the same moment, the
scenario names their methods, with the reason, in `racingRequests`. The order of
such questions that directly follow each other is then not compared.

Where two writers of the server store events at the same time, no wait helps.
Such a scenario names the event types and the reason in `racing`; their place
among the other events is then not compared (`lib/run/racing.mjs`), everything
else about them is. In every scenario a text delta that carries its turn item
along is compared as the two it could have been: which it is depends on whether
the server read both events at once.

A scenario with `tunnel: "<name>"` starts servers that have that public name
already, with `fake-cloudflared/cloudflared.mjs` as their `cloudflared`. Nothing
comes through it: the scenario sends the headers a tunnel would.

Upstream's writer keeps one of two writes of a thing that wait for it together.
A scenario where that happens says why in `uncounted`: the state at the end and
the kinds of events are then compared, not their number (`lib/run/uncounted.mjs`).
That lets much through: a state in between that is wrong, every event stored twice,
events that lost their run. So it is only for a writer that merges; for one event
more or less, name that event with a rule of its own, as the next two do.

Muse's adapter reports the thread `idle` when it opened a session, and only a run that
listens by then stores it: seldom, and on a busy machine now and then. talia hands the report on
in the same way (`publish` in `crates/talia-sessions/src/subscribers.rs`). A scenario where that
happens says why in `toldAsOpened`. That one report is then left out on both sides, with the
numbers after it counted without it (`lib/run/opening.mjs`, tried in `opening.test.mjs`).

A Stop that ends an agent's process has two writers for the end of a command it cuts off:
the adapter, and the release of the session. A scenario where that happens says why in
`endedTwice`, by turn item type. One second end is then left out, with the numbers after it
counted without it, if it is what the release writes: a copy of the open turn item, alone or
with its node's (`lib/run/twice.mjs`). A third end, or one that says more, is still a difference.
It is left out on both sides: talia has the two writers too (`write_lost_work` in
`crates/talia-sessions/src/released.rs` ends the open calls while the run may still be storing
what the adapter had queued), so it can write that end a second time by the same chance.

A command lost with its agent's process is ended by the session's release, with its node, or first by the
run, and then its node stays `running` for good. That too is chance on both sides. A scenario where it
happens says why in `racingNodeEnds`; the node's end is then not compared (`lib/run/nodeends.mjs`).

A delegated task's thread is named by chance, so the ids of its runs, nodes and
provider threads, which are hashes of that name, differ. A scenario with such a
task says why in `derived`, and those hashes are then paired up like any id
(`lib/run/derived.mjs`).

Where talia writes a key that the pinned upstream does not have, on purpose, the scenario
names it with the reason in `adds` (`adds: { retryOfRunId: "why" }`): the key is taken out of
talia's side, everything else is compared as ever.

A scenario on another agent spreads `scenarios/shared/antigravity.mjs`: `agent` puts
`fake-<agent>` on the `PATH`, `settings` are added to the server's first settings, and
`model` is what its threads use. `fake-agy/agy.mjs` lists the words it knows; it writes to
the same log as the fake `claude`.

## Showing that a difference is caught

`proof/altered-server.mjs` is upstream behind a proxy that replaces one text:

```sh
scripts/heavy parity/run 06-threads --against \
  "node $PWD/parity/proof/altered-server.mjs {upstream} {port} {base_dir} {project} 'Renamed thread=>Renamed threat'"
```

## Not covered

- `GET *`, the web app's files: upstream run from source has no built web app.
- Other providers than Claude and Antigravity, and whatever needs the network.
