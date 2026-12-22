# talia-pi

Pi as a provider: `packages/provider-pi/src/server` (`driver.ts`, `adapter.ts`,
`rpc.ts`, `status.ts`, `mcpInjection.ts`) on top of `pi --mode rpc`, one JSON
record a line. `PiFeature` registers it. The scripted agent is `parity/fake-pi`;
scenarios 57 (turns), 58 (title, tools, a command of an extension, work Pi
starts by itself) and 59 (undo
and fork), and the walk step "a thread of Pi".
Upstream's two browser scenarios about Pi (`parity/scenarios-upstream`, a chosen
model while Pi lists none, and usage of a session directory) pass on talia.

## What exists

- The provider list: installed or not, version and compatibility, signed in or
  not, models and their options, skills and commands, and upstream's words for
  what is wrong.
- A thread: streamed text and reasoning, tool calls (commands with output, file
  changes, extension tools), compaction, retries, notices and extension errors,
  extension status lines, token usage, Stop, steering, `/compact`, the same
  session after a restart, a new Pi after one that fails.
- What extensions ask: approvals (Supervised mode comes this way) and questions.
- Images and other attachments in a message.
- Work Pi starts by itself (`session/outside.rs`): held until a run of its own
  takes it, or a prompt that comes first does. A call that ends after its turn
  stays with that turn, and keeps the session and its run alive until then.
- Titles, branch names and commit messages written by a `pi` of its own
  (`text.rs`).
- Rollback and fork (`session/fork.rs`), by forking Pi's session tree before the
  first prompt that goes, checked against the tree first; records made before a
  turn named its session file are looked for in the sibling files. The tree
  rules (`history.rs`) are compared with upstream's own functions. A veto, no
  answer and a sibling file are tried against a scripted `pi`
  (`tests/it/rollback.rs`).

## Processes and access

- `rpc.rs` starts `pi` in a process group of its own and ends that group. Each
  command of Pi's bash has a group of its own, so every `pi` carries a mark in
  its environment (that of `talia-claude-cli`), and what still carries it is
  killed once that `pi` is gone, as upstream stops its systemd scope.
- Unlike upstream, that also ends what `systemd-run --user --scope` starts from
  Pi's bash, and a daemon an extension detaches during the inventory probe.
  Leftovers get KILL at once, not TERM and then KILL after 10 s.
- `launch.rs` refuses launch arguments that would undo what a session needs, and
  drops inherited MCP variables before it sets this session's.
- `session/native.rs` writes upstream's extension under the state folder and
  gives it the session's MCP endpoint and token through the environment.
- `session/fork.rs` reads the session files beside the thread's own (names and
  trees only, to find a checkpoint) and has `pi` write new ones. It deletes
  nothing.

## What is missing

- `pi-subagents`: async runs and subagent task rows. The `ask_user_question`
  route for an answer of the user's own words.
- Background and prepared compaction, prompt suggestions.
- A prompt that takes over Pi's own work before its run does: no test (it is a
  race against the run the server makes at once).
- A thread moved to another folder keeps its session file as it is; upstream
  copies it there.

## Surprises

- Each `pi` is marked with a random id. A test with counted ids kills the `pi`
  of the tests beside it.
- A response to a command is read off the lock: a dialog raised while a command
  is waited for must still be handled.
- Pi answers a `prompt` it handles itself (an extension's command) without
  starting an agent, so an idle probe (`get_state`) ends such a turn.
