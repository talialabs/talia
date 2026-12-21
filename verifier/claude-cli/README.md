> Captured 2026-12-07 with `claude` 2.1.337 and the options upstream `5c94125b` sets; the pin installs the same SDK (0.3.321). Check `tools/lib.mjs` against the pin before recapturing.

# Captures of the `claude` CLI's stream-JSON traffic

Upstream drives Claude through Anthropic's JavaScript SDK, which spawns `claude` and exchanges JSON lines with it. This directory holds recordings of that exchange, made with the real SDK, the real CLI and the options upstream sets. They are the evidence for [`docs/upstream/20-claude-cli-wire.md`](../../docs/upstream/20-claude-cli-wire.md), which explains every message.

Unlike `verifier/expected/`, these files are not an answer key: nothing compares against them byte for byte. They show what the wire looks like.

## What is here

| Path | What |
|---|---|
| `captures/<scenario>/launch-<n>.json` | Command line, working directory and Claude-related environment of the `n`th `claude` process the scenario started |
| `captures/<scenario>/wire-<n>.ndjson` | Every line that process read and wrote: `{"t": ms, "dir": "stdin"\|"stdout", "msg": {...}}`, plus `{"event": "stdin_eof"\|"stdout_eof"\|"exit"\|"signal"}` records. `stdin` is what the SDK sent to the CLI |
| `captures/<scenario>/stderr-<n>.txt` | The process's stderr, when it wrote any |
| `captures/<scenario>/driver.ndjson` | What the scenario script did at the SDK level (`query.open`, `prompt.offer`, callbacks and their answers, each message the SDK delivered), on the same clock |
| `captures/INVENTORY.md` | Every kind of line in the captures with its field names. Generated |
| `tools/record-claude` | The recording wrapper. It is given to the SDK as the `claude` executable and runs the real one |
| `tools/lib.mjs` | Opens a session with upstream's options and logs the SDK-level calls |
| `tools/scenarios/*.mjs` | One script per scenario |
| `tools/run.sh` | Runs one scenario |
| `tools/scrub.py` | Turns raw captures into the committed ones |
| `tools/inventory.py` | Writes `captures/INVENTORY.md` |

The list of scenarios and what each shows is in note 20, section 9.

## The captures are scrubbed

Raw captures contain the account's email and organisation, its usage figures, the names of its skills, plugins and MCP servers, and paths under the home directory. `scrub.py` replaces all of that and then checks its own output; its header lists every replacement, and note 20 repeats the list. Ids are renumbered per scenario, so the same id is still the same id within one scenario. Field names and structure are unchanged.

**Never commit a raw capture.** `run.sh` writes them outside the repository for this reason.

## Running a scenario again

This **spends quota on the account `claude` is logged in to**. Every prompt is tiny and almost every turn uses the cheapest model, but run only what you need. The scripts use the credentials already present and change no Claude configuration; each session does leave a transcript under the Claude config directory, in a project directory named after the throwaway working directory.

You need the upstream checkout (`scripts/setup-upstream.sh`) for its Node and its copy of the SDK, and `claude` on `PATH`.

```sh
export CLAUDE_WIRE_BASE=/some/dir/outside/the/repo     # default: $TMPDIR/talia-claude-wire
verifier/claude-cli/tools/run.sh plain                 # raw capture -> $CLAUDE_WIRE_BASE/raw/plain
python3 -I verifier/claude-cli/tools/scrub.py "$CLAUDE_WIRE_BASE/raw" "$CLAUDE_WIRE_BASE/work" plain
python3 -I verifier/claude-cli/tools/inventory.py > verifier/claude-cli/captures/INVENTORY.md
```

`scrub.py` with no scenario names scrubs every scenario found in the raw directory. It exits non-zero if anything that looks like an account detail is left; fix the scrubber, do not edit the output by hand.

`CLAUDE_WIRE_REAL` chooses the real executable (default: `claude` on `PATH`). The agent runs in `$CLAUDE_WIRE_BASE/work/<scenario>`, a directory with nothing in it, never in this repository or the upstream checkout.

A scenario's output depends on the model, so a rerun will differ in wording, in timing and sometimes in which tools the model picks. Two things to expect with newer CLI versions: the CLI refuses a bare `sleep N` (the scenarios use a loop of one-second sleeps), and a subagent runs in the background unless the prompt asks for the foreground.

## Adding a scenario

Copy `tools/scenarios/plain.mjs`. `open()` in `lib.mjs` takes the options that vary (`permissionMode`, `resume`, `mcpServers`, `overrides` for anything else) and returns the session with helpers `turn`, `offer`, `waitFor`, `call` and `close`. Keep prompts short and literal, name the scenario after what it shows, run it, scrub it, regenerate the inventory, and read the scrubbed files before committing.
