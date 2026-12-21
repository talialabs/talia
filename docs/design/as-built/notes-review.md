# Review of the first attempt's study material

What was brought from the first attempt, what was left behind, and why. Line numbers below are in the first attempt's copies.

## Private data

Searched: all of `docs/`, `verifier/` and `tools/` of the first attempt, and every file on `origin/main`, for account and organisation names, email addresses, tokens, home paths, host names, thread titles and conversation text.

No token, secret, account name, email address, organisation name, host name, real thread title or conversation text was found. The `claude` CLI captures are properly scrubbed: every free-text string in them is the scripted prompts and the model's answers to them. The other email addresses, `/Users/…` and `/home/…` paths are placeholders, upstream's own fixtures, or upstream's test users.

What was found is measurements of the user's real installation and one home path:

| Where (first attempt) | What | Done here |
|---|---|---|
| `docs/design/speed.md:565` | A home path with the user's account name | Not brought |
| `docs/design/try-it.md`, whole file | A usage profile of the real installation: what the person and agents did, counted | Not brought |
| `docs/design/rehearsal.md:21-49` | Row counts from a copy of the real database | Not brought |
| `docs/design/cutover.md` | Nothing identifying; describes the first attempt's state | Not brought |
| `docs/upstream/10-persistence.md:31,33,196,197,222,230-236,256,382,575,600` | Sizes and row counts of the real database | Removed from our copy |
| `docs/upstream/14-boot-mcp-feature-triage-memory.md:20,505-537` | Process id, uptime, child and desktop processes, and file sizes of a running installation | Removed from our copy |
| `docs/upstream/12-client-calls-and-socket-server.md:133,176-180` | Call counts from the installation's trace log | Counts removed, order of calls kept |
| `docs/upstream/23-mcp-tool-catalogue.md:5` and its table; `23-mcp-server.md:225,493` | How often each MCP tool was called | Counts removed |
| `tools/` | Nothing identifying. `tools/try-it/smoke.mjs:227` is a stub token | Not brought |

**Already public on `origin/main`** (history not rewritten):

- `docs/upstream/10-persistence.md` and `14-boot-mcp-feature-triage-memory.md` hold the same database sizes, row counts and process list as above.
- `docs/design/speed.md:283` calls the build machine a devbox; the file also names another project, Ferrum, 16 times. I could not tell whether that project is public.
- `verifier/expected/`: only upstream's own fixture paths and test users.

## What exists

- `tools/notes-drift/`: the drift table (`docs/upstream/drift.md`), the trust line on each note, a line-number remapper and a schema dump.
- `docs/upstream/`: the notes, `schema-head-133.sql` (first attempt, from a database) and `schema-head-173.sql` (the pin, from upstream's migrations).
- `verifier/claude-cli/`: the captures.
- Notes 11, 12, 10, 20, 07, 08, 16, 17, 01, 03, 05, 06, 02 and 04 are corrected against the pin. Each has a "Changed since 5c94125b" section.
- The core notes (16, 17, 01-06) were corrected from the diffs; unchanged passages were not reread and many inner line numbers are the remapper's approximations.
- In 07 the plain adapter path was read at the pin. 08 was corrected from the diff and its line numbers remapped; not every range was opened again.

## What is missing

- The other notes are not corrected; they were never planned. Each says so on its first line.
- The correction read diffs, not the files anew. New features with no trace in a note's files can be missed; `ProjectionStore.ts` was only grepped.
- The recorded behaviours in notes 11 and 12 (frames from a running upstream) were not re-recorded. The Effect runtime is unchanged.
- Notes 11 and 12 still name tests and tools of the first attempt that this branch does not have.

## What surprised us

- The old notes' line numbers are mostly wrong at the pin: only two notes keep trust above "low".
- The migration head moved from 133 to 173, and upstream now refuses a newer database.
- `ws.ts` and the client's state files were split up, so cited places moved far more than behaviour changed.
