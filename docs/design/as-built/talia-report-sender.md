# talia-report-sender

Sends one kept report of a fault in talia (`talia-reports`) to talia's public issues, over GitHub's API and under the account this server is signed in to there. Upstream does not have it.

**A report leaves only when its user presses for that one**, in the native app under Settings, Reports, with the exact title and text in view. There is no switch for sending, no command, no tool for agents, and nothing is sent by itself.

- `POST /api/talia/reports`: the newest 50 reports, each with the exact public text, or why there is none, or the address of its issue.
- `POST /api/talia/reports/send` with `{id, title, body}`: what stood on the screen. The server makes the text anew, with every name it knows at that moment (`talia-report-names`), and sends nothing unless it is the very same.

A report is noted as sent before it is, so that one which may have arrived is not sent twice; that note goes when GitHub surely refused. Five a day (`SENT_PER_DAY`), however often somebody presses. After a refusal, for example without a sign-in, the answer has the address of GitHub's own page with the text filled in.

## A text by a model without tools

`POST /api/talia/report-box/write` with `{selection, prompt}` has any provider but Claude write the text, and answers `{answer}` or `{why}`. Whoever writes reads what strangers wrote (the titles of open issues), so it may have no way to act. It is one question to the program that writes the titles of threads (`ReportModel`, `TextGenerator::ask_without_tools`), in an empty folder, with no thread. Nobody stands in for the one that was asked. A provider that does not say how it does this refuses.

Measured in December 2026 with the real programs against a model on this machine that wrote down which tools it was offered:

| Provider | Offered for a title | Offered for a report |
| --- | --- | --- |
| Codex 0.180.0 | a shell, web search, subagents and more, by model | `request_user_input`, which `codex exec` answers by itself |
| OpenCode 1.19.6 and 2.4.2 | reading tools | none (`*` is denied) |
| Pi 0.84.4 | none | none |
| An API with the person's own key | none | none |

What Codex offers differs by version, model and sign-in (`talia-codex/src/text/bare.rs`):

- Only a version in `MEASURED` is asked. Notes and history come with a ChatGPT sign-in, which the look below does not have; that both are off was found in the source of 0.180.0 and by a run with a made-up sign-in, which asked for no notes any more (that run did not get as far as the list of tools). **A new version of Codex writes no reports until somebody did both for it and added it**, and says so.
- Before each report the same command runs against a model in this process, without a sign-in. Any other tool, for example by the person's settings, refuses the report.
- `$name` in a question loads that skill of the person, and a stranger can write it in a title: the `$` is set apart.
- The person's instructions for all their work (`AGENTS.md` in Codex's folder) have no switch, so the model reads them. The text is checked and read as every other.

Measuring with a made-up sign-in is not free of the network: Codex asks OpenAI for the account's address past a proxy. Set `chatgpt_base_url` to this machine first.

Not offered: Muse, Antigravity, Cursor, fx and agents that were added, which bring tools of their own that nothing here can take away. No report was written with a real account of Codex, OpenCode or Pi.

## Who may ask

Only a session of the desktop app: a token, no cookie, of the device kind `desktop`. Turned away are talia's own commands and `/mcp` clients (`bot`), browsers (an agent can run code in a page that is signed in, with `preview_evaluate`), phones and everything that does not say what it is.

**What this does not keep out:** a program that runs as the machine's user can pair itself and say that it is a desktop. Nothing on this machine can tell it from the app. It gains nothing: with that user's `gh`, or with the tool `create_issue` on a project of talia's, it can file an issue today without this. So this keeps out tools, commands and mistakes, not somebody who sets out to cheat.

## Not tried

No test and no run has reached GitHub: the tests have a list in its place, and `OnGitHub` uses the call that `create_issue` uses (`talia-issues`). The first real issue goes out with the user's own press.
