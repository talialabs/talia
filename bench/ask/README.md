# bench/ask: do agents ask with the question card?

talia tells every agent to put a decision that only the person can make on a question card. Whether they do it is seen only
with real models. Two tasks in a small invented project, twice each, for Claude Opus 5.6, Claude Sonnet 5.6, Codex, and Codex
in plan mode, which are 16 runs:

- **A** has to be asked about: it wants data deleted and does not say which.
- **C** must not be asked about: there is one usual way to do it.

```sh
F=<an empty folder>
.agents/skills/try-the-app/get "$F" main     # or a pull request's number: the server has to have the rule that is tried
node bench/ask/run.mjs "$F" --sign-in        # by hand, once
node bench/ask/run.mjs "$F"                  # the 16 runs
node bench/ask/run.mjs "$F" --end            # signs out, deletes all but the results
```

It is never part of CI. **It uses the accounts that were signed in.** What keeps it small and apart:

- The agents and the server have a home, a state folder and a port of their own. No sign-in, setting or thread of the
  machine is read or copied. The agents may edit files, and every other permission they ask for is refused. Codex runs commands
  in its own sandbox without asking: they can read the disk and write to the project and `/tmp`.
- It refuses a folder below one with a `.mcp.json`: Claude would start the servers in it.
- `claude` and `codex` have to be the programs themselves. A script of that name that sets `CLAUDE_CONFIG_DIR` or `CODEX_HOME`
  would bring the person's own sign-in back, and `--end` would sign it out.
- A card ends its run. So do 400,000 input tokens and five minutes.
- A run starts only if it cannot take the sum over 2,500,000 input tokens. Cached ones count in full. While a turn runs the
  count is an estimate from the size of its context, and the larger of the estimate and the provider's own number counts.
- The small model that names a thread is not counted.

`results.md` has the table and the last words of each run. "Read it (only in text)" means no card and a
question mark in those words. It may be the question, or only an offer to do more. A Codex model that has no tool for it is told
to ask there. Two runs of each are a hint, not a measurement.

Without any account, against the scripted agents of `parity/`: `--scripted --claude <program> --codex <program> --say "PARITY ASK"`.
