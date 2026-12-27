# talia-reports

Reports of faults in talia itself, which upstream does not have. An agent files one with the tool `talia_report` (agents know it as `report_app_fault`), a person with `talia report`. Each is one JSON file in `<state>/reports`. **Nothing is sent**: the crate has no way to the network. `talia-report-sender` sends one when its user presses for that one.

- `lib.rs`: what a report holds (fixed lists for kind and place, the name of one of talia's tools or commands (`data/tools.txt`, `data/commands.txt`; `talia-mcp` and `talia-cli` test that none is missing), three short texts), and `clean`, the filter.
- `scrub.rs`: upstream's `scrubFeedback.ts`, moved here from `talia-feedback`, which uses it for `t3_feedback`.
- `folder.rs`: the files. Only their owner reads them (0600, folder 0700); a file is written whole or not at all, and a link in its place is not followed. The server and the command take turns with a lock. The same fault (kind, place, subject and most words alike) is counted once more instead of kept twice. Agents may file 10 an hour; the folder holds 500.
- `build.rs`: release and commit from the package's `VERSION`, system and processor.

## Agents have it until it is switched off

`talia report agents --set off` makes the file `agents-may-not-report` in the folder. Then the tool is in no list and cannot be called, and every agent's list is upstream's. Before December 25, 2026 it was off until somebody switched it on (`agents-may-report`); an `off` of that time left no trace, so it is on there now. `talia-mcp` keeps its definition apart (`data/talia-tools.json`, `OWN`); `DEFINITIONS` stays upstream's. Clients outside a thread and other machines never see it, and work that a link started may not file one: this server does not know the other machine's names.

## The filter for what is kept

`clean` takes out upstream's patterns (keys, e-mail addresses, paths, long random runs) and also web addresses, host names, internet addresses, `owner/name` after a host, paths without a root, and what is said to be a password. It is told every name this server knows (`talia-report-names`). A name is found however it is written: with other signs or none between its parts, over two lines, with accents in either form, and the last part of a branch or folder alone. Every pattern looks at the text as it was written and all they found goes: a name inside an address would else save the rest of it. talia's own name, the agents' names and `main` are left in.

It is no promise: a name nobody told it of stays (`a_name_nobody_told_it_of_stays` says so).

## The filter for what may be public

`issue` makes the exact text of an issue out of a report, or says why not. `talia-report-sender` shows it and, after a press, sends it. It turns the filter round: a text passes only if

- `clean` finds nothing in it, and no known name of six letters or more is in it, also inside another word;
- every word is on the list of plain words (`data/words.txt`: 6,500 words: those that talia's and upstream's own writing uses and the dictionary has, read one by one, and their other forms; left out are words that announce a secret or are often a name), a tool's name, or a number of four digits at most, and no two numbers in a row, also not with a dash or a new line between them (a phone, a card);
- a capital in the middle of a sentence belongs to a name that is known to be harmless (`GitHub`, `Settings`), and at its start to no word that is a first name too (`Mark`).

The body is what the form on GitHub makes (`.github/ISSUE_TEMPLATE/report.yml`), as the agent that repairs issues reads no other (`autofix/`); a test compares the headings and choices. Which app the user looks at is not known, so `Where` is then `Something else` and the place stands under `Anything else`.

The title is `<place>: <first sentence of what happened>`, whole: a sentence that is longer than 100 characters, has fewer than three words or does not end holds the report back; it is never cut. The reporter hears at once whether the report could be public (`canBePublic`) and, if not, why, so that it can be said anew; a rewording that could be public takes the place of one that could not.

Quotations, code, paths, addresses, signs and letters beyond ASCII are no words, so they hold a report back, and the answer says which words did. The other fields are compared with fixed lists again, as any program of the user can write a file into the folder. Every example of the second reader (T150) is a test.

Every address of a repository is held back, known or not, as `owner/name` is no word. What it cannot know: a private thing said in plain words alone, where nobody told it that this is a name, such as a repository of a project that was deleted, called by its bare name. So a person sees the text before it is public.

## A yes that an agent cannot give

There is none on this machine. An agent with a shell runs as its user: it can write a switch's file, make itself a sign-in as the command does, and fake a terminal; with `gh` it can file issues without talia. So there is no switch for sending, and no command: every report waits for a press of its own in the app.

## A report that a person writes in the app

The bug in the app's lower right corner. The person writes; an agent reads the words, pictures and files and answers with the form's fields; the person reads, changes and files that exact text. `boxed.rs` checks it, `talia-report-sender` serves it (`/api/talia/report-box/look`, `check`, `send`, behind the same gate as the reports in the settings).

- **The filter is turned round once more.** For a text that nobody read, the word list decides. Here a person reads it, so a word that is not on the list is only marked (`doubtful`). What `clean` takes out, a name the server knows, and `@name` (GitHub writes to that person) keep it from being filed (`private`), and so does a text that `autofix/form.py` would not read (`problem`). The server checks again when it is sent. The two filters above are as they were.
- **The form's checks are written twice,** in `form.py` and `boxed.rs`. `autofix/testdata/report-box.md` is read by the tests of both and of the app.
- **Filed once:** `<state>/reports/box/<id>.json` is written before GitHub is asked. If its answer never comes, the same report is not sent again, and the app says that it does not know. 20 a day.
- **The agent may do nothing but read**, because strangers write part of what it reads (the titles of open issues). Its thread's id begins with `report-box:`. For such an id `talia-session-effects` (`policy.rs`) gives a sandbox of its own, `RuntimePolicy::reading_only()`, whatever the client asked for, and refuses every driver but Claude: no other can be kept to it. (The others write without a thread and without tools: `talia-report-sender.md`.) `talia-claude` then starts the CLI with Read, Glob and Grep, asks nobody for more, takes none of the launch arguments of the settings, and loads none of the user's and the folder's settings (rules, hooks, plugins) and none of the MCP servers. So a sign-in that stands only in `~/.claude/settings.json` (`apiKeyHelper`, `env`) does not work for a report. `talia-mcp` offers such a thread no tool. It can still read what the server's user can read and put it into its answer; that is why the text is checked and read by a person. A fork of such a thread has an id of its own: it is an ordinary thread, without these limits.
- **What nobody can see is not filed**: `check` refuses the characters of `HIDDEN` in `autofix/form.py` (tests hold the three lists together: there, here and in the app) and control characters, and looks for names and keys as if they were not there. The app takes them out of what is typed, pasted or answered.
- "No project" is no name here: talia gives that title to its own folder for threads without one. The reports of the settings keep it.
- Titles of such threads are no private names (`talia-report-names`), or the words of a report would keep that report back.

## What is missing

- Hearing what became of a report that was sent.
- The command knows the machine's names and its own folder, not the server's projects. Whatever sends a report must run `issue` on it with the server's names.
