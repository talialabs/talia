# bench/apps: released apps side by side

Measures the released talia and the released T3 Code the way a person uses them: the same invented home, the same keys,
the same Mac, the same clock. Neither app helps or knows.

```sh
gh workflow run bench-apps.yml -R talialabs/talia            # the newest of both, five rounds, an hour and a half
gh workflow run bench-apps.yml -R talialabs/talia -f talia=<tag> -f t3=<tag> -f rounds=5 -f only=open,scroll
```

The table is in the run's summary; the artifact `bench-apps` has `results.md`, every single value (`results.ndjson`), the
machine (`machine.json`) and pictures of every step: its end, the moment that
counts as shown, and the one before it. `run.mjs` presses keys for the whole system and replaces
the apps' data in the home folder, so it starts on a GitHub's Mac only, and nowhere where there is data of either app already.

## How a time is taken

`watch.swift` records the app's window with ScreenCaptureKit, presses the key, and afterwards compares the pictures.
"Shown" is the first moment after which the part of the window that matters stays as it is at the end, but for a fifth of
the change: a spinner or an empty page is not the end. For a start it is but for a hundredth of the screen, because the
empty window alone is most of that change. A picture has the time at which it was on the display, so a value
is exact to one picture of a 60 Hz display, 17 ms.

- **The right thing has to be there.** At the end of a step macOS reads the window's text, and the words that belong
  there must be in it, where they can be told from what was typed. If they are not (an error page is quick too), the round
  counts as failed and is left out, and the table says so.
- **The terminal** is timed until its last line stands there: what is printed line by line has no "nearly".
- **Every picture is recorded.** Left alone, ScreenCaptureKit keeps back a small change, such as one letter, until
  something else changes. So `watch.swift` shows a dot of 4 points in the corner that changes all the time, for both apps.
- **Letters** are typed 400 ms apart. One that is not there by then counts as 400 ms.
- **Pauses in scrolling** count from the first to the last turn of the wheel.
- **Processor time and memory** are those of the app's programs, everything they started, and WebKit's processes that
  work for them; memory is macOS's own "footprint", which Activity Monitor shows. The stand-in for the agent is left out.
- **Rounds** begin from the same copy of the data, with the apps in turn first. The table has the middle one and the range.

## The home

`home.mjs` makes it, always the same: threads of 31, 600, 5,000 and 30,000 items, 150 more in the list, a project of 10,000
files with 60 changed. `turns.ndjson.gz` holds the plan of 40 turns: which steps an agent takes and how long its texts are,
in the proportions of real long threads, without a word of them. The words are drawn from a list. The rows are those that
T3 Code's server writes, and both apps read the same database. Agents are played by `parity/fake-claude`, so nothing is
sent anywhere and an answer comes at the same speed in both.

## What it does not say

- GitHub's Mac is a virtual one with 3 cores and a virtual graphics chip. A real Mac is quicker, and scrolling may differ
  most. Compare the apps within one run only: two runs get different machines.
- After a start T3 Code shows an empty new thread, and talia the thread that was open last.
- While an answer streams, T3 Code keeps your message at the top and talia follows the text. The table has what each needs
  for what it does.
- The graphics chip's load and the use of the battery are not measured.
- Both servers run on the same Mac as the app. A server elsewhere adds the network to both.
- When you quote a result, name both versions, the date and the machine, and take the rows where talia is slower too.
