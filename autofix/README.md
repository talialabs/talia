# autofix

Anybody's issue on GitHub becomes a merged repair without a person, or gets the label `autofix: needs a person`. After Hex (`anomalyco/hex`).
What is red on `main` goes the same way: the fixer writes that issue itself.

| Step | File | Sees | Can |
|---|---|---|---|
| 1 form | `form.py` | the issue's text | hand on its fixed fields, without what a person does not see, links and tags. An issue without the form goes to a person |
| 2 agent | `fixer.md` | the fields, the files of `main` | write files in a folder of its own. No shell, no web, no MCP server, no git |
| 3 gate | `gate.py` | the patch | say `clean`, `strict` or `person`. No AI |
| 4 reader | `reader.md`, `strict.md` | the fields, the patch, the files | say yes or no, or that a person decides. Reads only |
| 5 pull request | `issues` | what passed | `ci.yml` runs with no secrets, `agent-policy.yml` runs the gate of `main` once more |
| 6 merge | `issues` | what GitHub says of that very commit | squash. A test that is as red in the last complete run of `main` holds nothing up |

Red tests run once more first, as some are red only now and then. A no of the reader goes back to the agent twice, red checks three times. Then a person has it.

## A red `main`

The complete run of `main` (`clock.yml`, every four hours) ended red. Then `issues`:

1. runs the red jobs once more;
2. puts what is still red together, by module or by job (`broken.py`), and leaves out what an open issue of its own or a pull request with a title
   that begins with `fix` is about: open and touched within a day, or merged since that run began;
3. makes an issue `main is red: …` for each other one, with names and messages of the tests, under the name of the account it runs with. More than
   five modules are one issue. What came back twice within a week is opened again for a person, and what a person closed as not planned stays so for a week. The issue is public, so it is held against the list of private words;
4. repairs it as any other. The agent and the reader also get `main.md`, the log and the names of the newest commits. Before the merge, all tests run
   on the branch, as a pull request leaves out the slow ones, and each test that the issue names has to have passed there. When a job that names no tests is red both there and on `main`, a person decides.

An issue that no agent could repair stays open with its label. It is closed when a complete run has passed what it names.

## What holds for all

**Never without a person:** the checks and releases, these rules and those of the source, changes of the database's form, signing, the updater and the installer; whatever the reader says weakens who may
do what, can lose somebody's data, or changes what talia is. **Read strictly:** dependencies, build scripts, addresses, programs, the network,
`unsafe`, access, secrets, stored data, a test taken away, over 600 lines or 25 files. The lists are in `gate.py`.

**What keeps a stranger's text from the machine.** The agent's folder holds files and no git, and what it wrote is read as bytes and put into git
by its hash: a `.git` made there would otherwise name a program for our git to start. Claude's file tools do not leave the folder, not over a
link either (tried with 2.1.353 on Dec 25, 2026). Its process gets five variables of the environment. Nothing of a repair is compiled or run
here, only at GitHub. What a run of an `agent/` branch leaves there is used by no other run (`scripts/ci-kept`).

**Limits:** 3 issues of one person in a day, except for those that `unlimited` names; 3 open at a time, and no limit for all together. For `main` 6 a day of their own, at most 2 of the 3. An issue that has an assignee is left alone. What breaks on the way is tried again, at last
once an hour, 30 times in all; a question that Claude does not answer although it has room, twice; for one issue it is asked 15 times at most. GitHub's checks have six hours. Then a person has it.

## Running it

`autofix/issues` every two minutes, on one machine, in a checkout of its own that is brought to `origin/main` before each start. It needs `gh`,
`claude`, `rustfmt`, the hook before a push with its list of private words, and `~/.config/talia/autofix.json`:
`{"accounts": ["~/.claude-…"], "model": "claude-opus-5-6", "unlimited": [1234]}`; the next account is asked when one has no room. `unlimited` has the numbers
of accounts at GitHub (`gh api users/<login> -q .id`), as a login can go to somebody else. Their issues also go first.

- On: `gh variable set AUTOFIX --body on -R talialabs/talia`. Off: the same with `off`, or a file `OFF` in `~/.local/state/talia-autofix`.
- What it did: `log` there, and `<issue>/state.json` with what the agent, the gate and the reader said.
- One more try for an issue: take its label off and delete its folder there.
- `autofix/issues --dry` shows what it would take. Tests: `python3 -m unittest discover -s autofix`.
