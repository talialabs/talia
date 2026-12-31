# Native app: workflows

The page of `_chat.workflows.tsx`, entered from the sidebar's foot while the server has workflows
switched on, unless hidden under "Navigation entries".

## What exists

- "All runs" and "Needs you", a filter, skipped runs on request.
- A run with its steps, followed while it goes on; child runs; its agents' threads open.
- Resume a paused run, stop one after a question, answer what a run asks, with the reason a choice
  needs.
- The definition files: list, a code editor, new, save, delete. Ctrl/⌘ S saves. A draft stays when
  the page is left and when the server is paired again; the app and its window ask before they go
  with one unsaved. A change that got no answer is said to be unknown, not to have failed.
- The page's keys (J, K, 1 to 9, Return, R, O, /, Escape). No choice is taken within 400 ms of a
  question coming into place by itself; one closed somewhere else keeps its place and says so.
- In a thread whose agent runs a workflow of its own (Claude's `Workflow` tool), the details card
  has its phases and agents, their threads open from there, and it can be stopped
  (`client/src/workflows/tool.rs`, `workflows_view/in_thread.rs`).

- What a run links to (issue, pull request, thread) opens in the app's own view in the place of
  the run or the question, from a chip or with L. A question's choices stay below it; Escape and
  "Back to …" put it away; moving to another row shows that run's subject or closes it
  (`app/workflows/beside.rs`, `workflows_view/beside.rs`). A thread is read and written to as a
  side chat is; other kinds of link open in the browser.
- In the editor, the lines the listed problems name are underlined and marked beside the number,
  and a press on such a problem goes there. The web app marks only what the last save found, and
  its list is not pressable.
- A workflow's own thread opens with its plan in place of the script: phases, agents and the
  script, folded after 10 lines (`app/workflows/opening.rs`). The thread above is followed for the
  agents. No hover card on an agent.
- A kind picked under "Needs you" that no question has any more still narrows, as on the web: the
  list says how many wait outside the filter and offers "Show all".

Where it lives: `client/src/workflows.rs` and `workflows/` (requests and pure rules),
`app/src/app/workflows.rs` and `workflows/` (state), `app/src/workflows_view.rs` and
`workflows_view/`.

- Below 720 wide the list and the picked row take turns ("Back to the list", Escape, Return).
- The columns beside the names of the list are as wide as what they say, measured, and a list under 480
  has no track of steps (the web app hides it on a narrow screen). The list has 42% of a wide page, 440 to 620.
- The list is narrowed by workflow under "All runs", by kind of question under "Needs you", where
  the order is the oldest or the newest first.
- The question before quitting or closing names each unsaved file and its server, and brings the
  window back first (not tried on a hidden window: headless has none).

## Other servers

The header of the runs has an "Environment" picker once another connected server has workflows on.
Choosing one brings that server to the front with its workflows page (the app shows one server at a
time), so a run's threads open where they live. The page that is left stops following its list.

## What is missing

- "All servers" in the definitions view, and picking a server there.
- The way to the page is offered only when the server in front has workflows on (the web app offers
  it when any connected one has).

## Tests

`app/tests/it/workflows.rs`. Two of them use a real server. The one of a run needs `node` 22.18 or
newer on `PATH`, as the server does to run definitions: a machine without it says so in the failure.
Saving the template needs a newer Node still (see below); `. scripts/upstream-env.sh` gives one.
The one of a thread's own workflow uses the scripted agent of `testing/src/claude.py`, which was
given such a workflow for it (the server's `fake-claude` has none).

## What surprised

- A definition with no `import` or `export`, which the new-file template is, is refused by Node
  22.21 ("The default export is not a workflow…") and taken by Node 26: the server tells CommonJS by
  a name only newer Node gives. Upstream's code is the same.

- Steps do not move a run's `updatedAt`, so a run under way is read again on any change of the list.
- The stream sends the whole list again on every reload of the definitions; its `revision` is the
  sign to read the files again.
