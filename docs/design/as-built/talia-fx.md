# talia-fx

fx (`fx acp`) on top of `talia-acp`. Upstream: `packages/provider-fx/src/server/`.

## What exists

- The provider list's entry: whether fx is there, the sign-in of its default
  backend and of each other one (gateway, google, codex, grok and the endpoints
  in fx's `settings.json`), their models with reasoning levels, and the skills
  of a folder, found as fx finds them.
- Threads: the mode follows the thread's access and is locked to it; a model
  slug `backend:model` writes the backend and then the model; `default` is what
  `fx status` says in the thread's folder; effort; permissions; subagents;
  a message into a running turn when fx says it can take one; Stop closes the
  session and the next turn starts a new process.
- `tests/oracle/fx.mjs` records what upstream's own code does with the same
  inputs; `regenerate.sh` writes `data/capabilities.json` and the fixture.
- `parity/fake-fx/fx.mjs` is the scripted fx of the parity scenario
  (`54-fx-thread`) and of the walk. No real fx has been run.

## Missing

- Maintenance: no look for a newer version and no `fx upgrade`. talia does that
  for no provider.
- Text generation: upstream's fx has none either.
- Suggestions of the next prompt: upstream asks an ACP agent for them when the
  setting is on; talia shows none from any ACP agent and does not ask.

## Not known

No real fx has been run. In particular: when fx answers a prompt marked as a
steer. talia (as upstream) takes that answer for the end of the turn, so the
scripted fx answers it when the turn ends.

## What surprised

- fx says a failed tool call during a Stop was cancelled; only then is it
  interrupted, and subagents keep their own outcome.
- A session is closed on Stop even where fx does not advertise `session/close`.

## Elsewhere

`talia-acp` got hooks for fx (`steer_meta`, `closes_session_on_stop`,
`cancel_check`, `apply_mode`, `Runtime::prompt_with` and `cwd`, and
`close_session` says whether it was taken), and `talia-acp-registry` a bounded
command runner that takes a folder (`to_end_in`).

Two things fx showed up that hold for every ACP agent: a subagent's result is
written as the reply in its thread, and `initialize` tells version 2 of the
protocol only what upstream tells it.
