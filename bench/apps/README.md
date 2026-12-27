# bench/apps: released apps side by side

Measures the released talia and the released T3 Code the way a person uses them: the same invented home, the same keys,
the same machine, the same clock. Neither app helps or knows. In three setups, each a job of its own:

| `where` | |
| --- | --- |
| `mac` | the app with its server, on a Mac |
| `linux` | the app with its server, on Ubuntu |
| `linux-remote` | the app on Ubuntu, and the server that is released for Linux behind a network, as on another machine |

```sh
gh workflow run bench-apps.yml -R talialabs/talia            # the newest of both, five rounds, all three setups, about two hours
gh workflow run bench-apps.yml -R talialabs/talia -f talia=<tag> -f t3=<tag> -f rounds=5 -f only=open,scroll -f where=linux
```

The tables are in the run's summary; the artifacts `bench-apps-<where>` have `results.md`, every single value (`results.ndjson`), the
machine (`machine.json`) and pictures of every step: its end, the moment that counts as shown, and the one before it.
`run.mjs` has the steps and is the same everywhere; `mac.mjs` and `linux.mjs` know how an app is started, sized and ended,
and `watch.swift` and `watch.cpp` press the keys and record. It presses keys for the whole system and replaces the apps'
data in the home folder, so it starts on GitHub's machines only, and on a Mac not where there is data of either app already.

## How a time is taken

`watch.swift` records the app's window with ScreenCaptureKit, presses the key, and afterwards compares the pictures.
"Shown" is the first moment after which the part of the window that matters stays as it is at the end, but for a fifth of
the change: a spinner or an empty page is not the end. For a start it is but for a hundredth of the screen, because the
empty window alone is most of that change. A picture has the time at which it was on the display, so a value
is exact to one picture of a 60 Hz display, 17 ms.

- **The right thing has to be there.** At the end of a step macOS reads the window's text, and the words that belong
  there must be in it, where they can be told from what was typed. If they are not (an error page is quick too), the round
  counts as failed and is left out, and the table says so.
- **Pictures and videos** are timed until nothing changes any more where the thread ends: a picture that is half there is
  not shown. With the server on another machine that is 62 ms away there and back in this group, at 20 Mbit/s, and what
  came from it is counted at the network, all of it, not the files alone: in the whole step (15 s, or 8 s when it is opened again)
  with the three seconds before it, and for the first opening of the pictures also until those in sight are whole and ten seconds later. So a picture that an app shows from its own disk is
  seen there, also after it was quit and started; what an app loads during that start itself is not in the number. The group
  is the last of a round, after what the memory is counted for, and begins from the kept home again.
- **The terminal** is timed until its last line stands there: what is printed line by line has no "nearly".
- **Every picture is recorded.** Left alone, ScreenCaptureKit keeps back a small change, such as one letter, until
  something else changes. So `watch.swift` shows a dot of 4 points in the corner that changes all the time, for both apps.
- **Letters** are typed 400 ms apart. One that is not there by then counts as 400 ms.
- **Pauses in scrolling** count from the first to the last turn of the wheel.
- **Processor time and memory** are those of the app's programs, everything they started, and WebKit's processes that
  work for them; memory is macOS's own "footprint", which Activity Monitor shows. The stand-in for the agent is left out.
  It is looked twice a second: a program that comes and goes between two looks, a short `git`, is missed. 100 % is one core.
- **A sent message** is timed where it stands, and not by the page around it, which changes before.
- **Rounds** begin from the same copy of the data, with the apps in turn first. The table has the middle one and the range.

### On Linux

- The screen is Xvfb's, with openbox and no graphics chip. X11 says when something is drawn (XDamage), and `watch.cpp` takes
  a picture then, at most 120 a second. So every change is recorded, no dot is needed, and a value is exact to about 10 ms.
- The rule for "shown" is the same. The words are read by tesseract. It does not read the words that a search has marked,
  so there it looks for those before the mark.
- **Memory** is every page once, with shared ones divided among those that share them (PSS). While something is timed only
  the pages of a process' own are counted, because asking for more holds it up; the shared ones are added from the end.
- **The server by itself** is the process of the app's server and all that it started; the rest is the app.
- Ubuntu's own player of videos (GStreamer with its H.264) is installed: talia plays with it. T3 Code has its own.
- bash prints nothing before its prompt, so the terminal counts as open when that first line is there.
- The wheel turns a notch at a time. How far a notch goes each app decides.

### Behind a network

The server has a network of its own (`ip netns`), 20 ms there and back and 100 Mbit/s (`WAY` in `linux.mjs`), and a home of its
own with the threads and the project. The app has an empty home, and is paired with the server once by the link that
`pair` prints, before the rounds. That it answers is asked over that network, after a start with an empty disk cache; before anybody is connected the
server is watched for 30 seconds. Both apps also start the server that they have for their own machine; it counts for the app.
When the app starts with an empty disk cache the server runs already. Its network does not lead to the internet.

## The home

`home.mjs` makes it, always the same: threads of 31, 600, 5,000 and 30,000 items, 150 more in the list, a project of 10,000
files with 60 changed. One thread has twenty screenshots of 0.2 to 1.9 MB, ten sent and
ten named by answers, and one a recording of 4 MB whose index is at its end (`media.mjs`). `turns.ndjson.gz` holds the plan of 40 turns: which steps an agent takes and how long its texts are,
in the proportions of real long threads, without a word of them. The words are drawn from a list. The rows are those that
T3 Code's server writes, and both apps read the same database. Agents are played by `parity/fake-claude`, so nothing is
sent anywhere and an answer comes at the same speed in both.

## What it does not say

- GitHub's Mac is a virtual one with 3 cores and a virtual graphics chip. A real Mac is quicker, and scrolling may differ
  most. Compare the apps within one run and one setup only: each job gets another machine.
- GitHub's Linux machine has no graphics chip: the processor draws, for both apps. On a PC with one both need less of it, and
  not by the same share.
- The other machine is none: app and server share four cores. What a real one adds, a slow disk or a busy network, is not there.
- Do not compare the memory of a Mac with that of Linux: the two systems count differently.
- After a start T3 Code shows an empty new thread, and talia the thread that was open last.
- While an answer streams, T3 Code keeps your message at the top and talia follows the text. The table has what each needs
  for what it does.
- The graphics chip's load and the use of the battery are not measured.
- A Mac's app with a server on Linux is not measured.
- When you quote a result, name both versions, the date and the machine, and take the rows where talia is slower too.
