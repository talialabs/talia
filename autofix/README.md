# autofix

Anybody's issue on GitHub becomes a merged repair without a person, or gets the label `autofix: needs a person`. After Hex (`anomalyco/hex`).
What is red on `main` goes the same way: the fixer writes that issue itself.

| Step | File | Sees | Can |
|---|---|---|---|
| 1 form | `form.py` | the issue's text | hand on its fixed fields, without what a person does not see, links and tags. An issue without the form goes to a person, but for a trusted account's |
| 2 agent | `fixer.md`, `fixer-trusted.md` | the fields, the files of `main` | write files in a folder of its own. No shell, no web, no MCP server, no git |
| 3 gate | `gate.py` | the patch | say `clean`, `strict` or `person`. No AI |
| 4 reader | `reader.md`, `strict.md`, `reader-trusted.md` | the fields, the patch, the files | say yes or no, or that a person decides. Reads only |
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

## Trusted accounts

The issue of an account that `trusted` names needs less. The list is on the machine and never here, not even in a pull request.

- No limit in a day or at a time, and it goes before strangers'.
- No form: the agent gets the title and the text as GitHub shows them. A comment in the text, the words of a picture, what is crossed out
  and the address behind a link are taken out.
- A wish counts as a fault does, also one that changes what talia is. The agent says in the pull request what it decided.
- What the gate finds as `strict`, size too, is a place for the reader to look at and no reason for a no. The reader asks whether it is what
  was asked for, whether it is right and what it breaks, not whether the issue is an attack.
- The reader's no goes back to the agent four times, red checks six times.

What stays with a person is the same as for everybody: the gate's list, what weakens who may do what, what can lose stored data. Such an issue
gets a second label beside `autofix: needs a person`: `protected files`, `who may do what` or `stored data`. Without a second label
it is something else, most often that no agent managed it. The reason is in `log`.

**Whose words count.** Only what the account itself opened and edited. It is a stranger's issue again, form and limits and all, when somebody
else edited the text or the title once, when it was transferred here or made by an app, when the history of edits is longer than a hundred, or when it looks like one that
the fixer wrote itself for a red `main` (that has the name of the account it runs with). Comments are read from nobody. Words are taken once, when the
repair begins. What the account pasted from others is its text too: both agents are told that this shows what is meant and asks for nothing.

An account that comes onto the list changes nothing for what is begun or has its label; one that goes off it stops its open repairs. The check
on GitHub knows nothing of all this: it asks the same of every branch of an agent.

## What holds for all

**Never without a person:** the checks and releases, these rules and those of the source, changes of the database's form, signing, the updater and the installer; whatever the reader says weakens who may
do what, can lose somebody's data, or changes what talia is (a trusted account may ask for that). **Read strictly:** dependencies, build scripts, addresses, programs, the network,
`unsafe`, access, secrets, stored data, a test taken away, over 600 lines or 25 files. The lists are in `gate.py`.

**What keeps a stranger's text from the machine.** The agent's folder holds files and no git, and what it wrote is read as bytes and put into git
by its hash: a `.git` made there would otherwise name a program for our git to start. Claude's file tools do not leave the folder, not over a
link either (tried with 2.1.353 on Dec 25, 2026). Its process gets five variables of the environment. Nothing of a repair is compiled or run
here, only at GitHub. What a run of an `agent/` branch leaves there is used by no other run (`scripts/ci-kept`).

**Limits:** 3 issues of one person in a day, except for those that `unlimited` or `trusted` names; 3 open at a time without those of trusted accounts, and no limit for all together. For `main` 6 a day of their own, at most 2 of the 3. An issue that has an assignee is left alone. What breaks on the way is tried again, at last
once an hour, 30 times in all; a question that Claude does not answer although it has room, twice; for one issue it is asked 15 times at most (three times and 30 for a trusted account). GitHub's checks have six hours. Then a person has it.

## Running it

`autofix/issues` every two minutes, on one machine, in a checkout of its own that is brought to `origin/main` before each start. It needs `gh`,
`claude`, `rustfmt`, the hook before a push with its list of private words, and `~/.config/talia/autofix.json`:
`{"accounts": ["~/.claude-…"], "model": "claude-opus-5-6", "unlimited": [1234], "trusted": [1234]}`; the next account is asked when one has no room. `unlimited` and `trusted` have the numbers
of accounts at GitHub (`gh api users/<login> -q .id`), as a login can go to somebody else. Their issues also go first.

- On: `gh variable set AUTOFIX --body on -R talialabs/talia`. Off: the same with `off`, or a file `OFF` in `~/.local/state/talia-autofix`.
- What it did: `log` there, and `<issue>/state.json` with what the agent, the gate and the reader said.
- One more try for an issue: take its labels off and delete its folder there.
- `autofix/issues --dry` shows what it would take. Tests: `python3 -m unittest discover -s autofix`.
