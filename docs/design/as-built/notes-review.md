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
