# talia-report-sender

Sends one kept report of a fault in talia (`talia-reports`) to talia's public issues, over GitHub's API and under the account this server is signed in to there. Upstream does not have it.

**A report leaves only when its user presses for that one**, in the native app under Settings, Reports, with the exact title and text in view. There is no switch for sending, no command, no tool for agents, and nothing is sent by itself.

- `POST /api/talia/reports`: the newest 50 reports, each with the exact public text, or why there is none, or the address of its issue.
- `POST /api/talia/reports/send` with `{id, title, body}`: what stood on the screen. The server makes the text anew, with every name it knows at that moment (`talia-report-names`), and sends nothing unless it is the very same.

A report is noted as sent before it is, so that one which may have arrived is not sent twice; that note goes when GitHub surely refused. Five a day (`SENT_PER_DAY`), however often somebody presses. After a refusal, for example without a sign-in, the answer has the address of GitHub's own page with the text filled in.

## Who may ask

Only a session of the desktop app: a token, no cookie, of the device kind `desktop`. Turned away are talia's own commands and `/mcp` clients (`bot`), browsers (an agent can run code in a page that is signed in, with `preview_evaluate`), phones and everything that does not say what it is.

**What this does not keep out:** a program that runs as the machine's user can pair itself and say that it is a desktop. Nothing on this machine can tell it from the app. It gains nothing: with that user's `gh`, or with the tool `create_issue` on a project of talia's, it can file an issue today without this. So this keeps out tools, commands and mistakes, not somebody who sets out to cheat.

## Not tried

No test and no run has reached GitHub: the tests have a list in its place, and `OnGitHub` uses the call that `create_issue` uses (`talia-issues`). The first real issue goes out with the user's own press.
