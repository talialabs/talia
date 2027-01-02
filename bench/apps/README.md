# bench/apps: released apps side by side

Measures the released talia and the released T3 Code the way a person uses them: the same invented home, the same keys,
the same machine, the same clock. Neither app helps or knows. In three setups, each a job of its own:

| `where` | |
| --- | --- |
| `mac` | the app with its server, on a Mac |
| `linux` | the app with its server, on Ubuntu |
| `linux-remote` | the app on Ubuntu, and the server that is released for Linux behind a network, as on another machine |

```sh
gh workflow run bench-apps.yml -R talialabs/talia            # the newest of both, all three setups, on three machines each with four rounds, about two hours
gh workflow run bench-apps.yml -R talialabs/talia -f talia=<tag> -f t3=<tag> -f machines=1 -f rounds=4 -f only=open,scroll -f where=linux
```

The tables are in the run's summary; the artifacts `bench-apps-<where>` have `results.md`, every single value (`results.ndjson`, with
`on` for which machine) and the machines (`machine.json`). `bench-part-<n>-<where>` is what one machine measured, with its own table
and pictures of every step: its end, the moment that counts as shown, and the one before it.
`run.mjs` has the steps and is the same everywhere; `mac.mjs` and `linux.mjs` know how an app is started, sized and ended,
and `watch.swift` and `watch.cpp` press the keys and record. It presses keys for the whole system and replaces the apps'
data in the home folder, so it starts on GitHub's machines only, and on a Mac not where there is data of either app already.

## How a time is taken

`watch.swift` records the app's window with ScreenCaptureKit, presses the key, and afterwards compares the pictures.
"Shown" is the first moment after which the part of the window that matters stays as it is at the end, but for a fifth of
the change: a spinner or an empty page is not the end. For a start it is but for a hundredth of the screen, because the
empty window alone is most of that change. A picture has the time at which it was on the display, so a value
is exact to one picture of a 60 Hz display, 17 ms.

- **Until nothing changes any more** counts for the start too, but for a thousandth of the screen. talia shows the list and the page
  first as it kept them at the last time, and what its server says comes into them later (the branch, the changed files); T3 Code
  shows nothing of them before its server answers. So quote both rows of a start: when a person can read, and when all is there.
- **From the start to a thread's messages** is what a person does in the morning: start the app, see the list, press a thread,
  read. `watch` knows from a picture made before the rounds how the list looks in that app, and presses the thread's key as soon as
  four fifths of the list's text stand there, and again every 0.7 s until the thread's page stands (`presses`). An app that is slow with it can so get
  further presses while it loads, which should change nothing, because the thread is open already; one that did not take the first loses 0.7 s. A round in which the list did not come, or nothing had to be pressed, has failed. It ends when the thread's
  last page stands. Another thread was open when the app was quit, because talia shows the last one by itself. A person needs a moment to look and to press; that is not in it, for neither.
- **The right thing has to be there.** At the end of a step macOS reads the window's text, and the words that belong
  there must be in it, where they can be told from what was typed. If they are not (an error page is quick too), the round
  counts as failed and is left out, and the table says so.
- **Pictures and videos** are timed until nothing changes any more where the thread ends: a picture that is half there is
  not shown. With the server on another machine that is 62 ms away there and back in this group, at 20 Mbit/s, and what
  came from it is counted at the network, all of it, not the files alone: in the whole step (15 s, or 8 s when it is opened again)
  with the three seconds before it (75 in the step after a quiet minute, whose download the table does not show), and for the first opening of the pictures also until those in sight are whole and ten seconds later. So a picture that an app shows from its own disk is
  seen there, also after it was quit and started; what an app loads during that start itself is not in the number. The group
  is the last of a round, after what the memory is counted for, and begins from the kept home again.
- **The first video** is the first since the home was put back, so on Linux the first that the app has ever shown. On a Mac, what the
  system itself keeps elsewhere stays from the round before. On Linux both the system and talia then make things that stay on the
  disk: GStreamer its list of plugins (talia has it made five seconds after its first start), and, where there is no graphics chip, as on GitHub's machines, the programs that draw in its
  place (talia since December 2026 a second after the picture stands, or when the pointer comes to the video, which no row times). A person meets that once. The row after a quit and a start is the same video on a later start, with what was made and
  kept on the disk; an app that keeps the file too need not load it again, as it would a new video.
- **After a quiet minute.** An app has connections open from what it fetched a moment ago, and a thread that is opened soon after a
  start uses them. So the thread of pictures is opened for the first time once more, from the kept home, after both apps were left alone
  for 75 seconds: talia closes a connection that nobody used for a minute. Only with the server on another machine; on the same one a
  connection takes no time.
- **The terminal** is timed until its last line stands there: what is printed line by line has no "nearly".
- **Every picture is recorded.** Left alone, ScreenCaptureKit keeps back a small change, such as one letter, until
  something else changes. So `watch.swift` shows a dot of 4 points in the corner that changes all the time, for both apps.
- **Letters** are typed 400 ms apart. One that is not there by then counts as 400 ms.
- **Scrolling** is a wheel that turns 60 times a second for five seconds, by an exact clock of its own. The table says how often it turned,
  and how often the page moved. The page has moved when at least half of the written lines in its middle part (`page` in `watch.swift`) are others than
  when it moved last; a mark that blinks or a line that fades is no movement. It stands still from one movement to the next.
  A page with nothing on it cannot be seen to move, so such a time counts as standing still and as empty, in both rows. When a
  turn comes later than the next one is due (17 ms), a pause could be the wheel's and not the app's: that round has failed, and the table says how many
  of each app did. The wheel goes before everything else that wants the processor, but the app's own load can still make it late, so the rounds that are
  left may be the calmer ones of that app. So when one app lost more rounds in this way on a machine than the
  other, each one more counts as its worst there, the late round's own value looked at too, and an app is named as better only if it is so with and without that,
  with the smaller of the two differences; else the row says "not told". The middle and the range are those of the good rounds. A page
  is half empty when no text stands in half the height of that part: what was scrolled to and had not been drawn yet. How far the
  same wheel goes each app decides, so that is not compared.
- **The command palette** is timed until nothing changes any more, but for 0.4 % of what is looked at. Until 28 December 2026 a fifth of the change was
  allowed to be missing, and because talia darkens the whole page that was much, and its palette was still half transparent.
- **Processor time and memory** are those of the app's programs, everything they started, and WebKit's processes that
  work for them; memory is macOS's own "footprint", which Activity Monitor shows. The stand-in for the agent is left out.
  It is looked twice a second: a program that comes and goes between two looks, a short `git`, is missed. 100 % is one core.
- **A new thread** is timed until less than 0.05 % still changes (`fine_ms`), about 57 of the 115,000 points that are looked at. Until January 2027 it
  was 0.4 % as for the palette, and the clock stopped for talia while the name of the branch was still missing. The text cursor that blinks in both apps is smaller
  than that and holds up neither, so nothing is masked. Should something larger go on blinking, the end comes too late or never, and the round has failed, for
  either app. The kept pictures `-fine` and `-fine-before` are that moment and the one before it.
- **The ninth thread**, only with the server on another machine: talia fetches the five newest threads of such a machine while nobody touches it, and the four
  measured ones are among them, so their "first time" is the first time they are shown. `open-ninth` opens one of 600 items that is not among them, after three seconds in
  which talia may fetch. It has the last place with a key of its own in both apps (the ninth), so the clock starts at the same press as for the others, no list is scrolled, and
  nothing tells an app beforehand: talia also loads the thread under a pointer that rests and the one that the palette would open.
  What comes over the network in the step is counted, and when it is less than 0.02 MB the app had the thread already and the round has failed. On the same machine nothing is fetched
  ahead, and the row would only repeat that of 600 items.
- **A sent message** is timed where it stands, and not by the page around it, which changes before.
- **At rest** is after everything else. In the half minute after the start T3 Code is still busy with it: do not quote that row as "idle".
- **Motion** on a Mac: GitHub's ask for reduced motion, and then both apps leave out what moves. Since 2 January 2027 `mac.mjs` switches
  that off for both, as most people have it. So a Mac's older values cannot be compared with later ones, most of all those of what opens or streams.
- **Rounds** begin from the same copy of the data, with the apps in turn first. The table has the middle one and the range.
- **Several machines** measure the same, because GitHub's are not equally quick: T3 Code's start on a Mac took 4.6 s on one day and
  5.1 s on the next, talia's 1.1 s and 0.95 s. Both apps are compared on each machine by itself. The last column says which is better
  and how many times, and in brackets what the single machines say. Where they disagree, where one of them has less than 5 %, or where the rounds disagree, it says "no clear difference",
  and it names nobody from fewer than four rounds. A machine that did not come to the end is left out, and the table says so.
- `TALIA_AGENT_SCOPES` is empty for both: talia would otherwise put each agent into a group of its own through systemd, which the
  invented home of a round does not have. It changes nothing that is measured on a Mac.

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
- The wheel turns a notch at a time, 60 a second too. How far a notch goes each app decides.

### Behind a network

The server has a network of its own (`ip netns`), 20 ms there and back and 100 Mbit/s (`WAY` in `linux.mjs`), and a home of its
own with the threads and the project. The app has an empty home, and is paired with the server once by the link that
`pair` prints, before the rounds. That it answers is asked over that network, after a start with an empty disk cache; before anybody is connected the
server is watched for 30 seconds. Both apps also start the server that they have for their own machine; it counts for the app.
When the app starts with an empty disk cache the server runs already. Its network does not lead to the internet.

## The home

`home.mjs` makes it, always the same: threads of 31, 600, 5,000 and 30,000 items, a second one of 600 in ninth place, 150 more in the list, a project of 10,000
files with 60 changed. One thread has twenty screenshots of 0.3 to 1.9 MB, ten sent and
ten named by answers (the two in sight when it opens are of like size, see below), and one a recording of 4 MB whose index is at its end (`media.mjs`). `turns.ndjson.gz` holds the plan of 40 turns: which steps an agent takes and how long its texts are,
in the proportions of real long threads, without a word of them. The words are drawn from a list. The rows are those that
T3 Code's server writes, and both apps read the same database. Agents are played by `parity/fake-claude`, so nothing is
sent anywhere and an answer comes at the same speed in both.

From a server on another machine talia's app asks for these pictures with only as many pixels as it draws, and opens the file itself
when one is pressed (docs/design/as-built/native.md, "Smaller copies"). T3 Code gets every file whole. So in the rows of a far server
the two do not move the same number of bytes, on purpose.

### Why the two pictures in sight are of like size

When the thread of pictures opens, two are in sight: the last that was sent and the last that an answer names. Until 27 December 2026
the first had 1.1 MB and the second 0.2 MB. That measured the test's own data and not the apps:

- Linux speeds a connection up step by step. When two answers begin together and the small one goes first, it stops too soon with the
  large one, which then takes only about 13 of 20 Mbit/s. When the large one goes first, both together fill the line.
- Which goes first says nothing about how quick an app is: talia's server always answered the named one first and T3 Code's the sent
  one, whatever their size and whichever was asked for first. More rounds do not even that out.

So the sizes decided who was quicker. The servers of talia 0.1.0-rehearsal.51 and T3 Code 0.1.19-nightly.20261227.6872 by themselves,
asked for both pictures at once on two open connections, 62 ms there and back at 20 Mbit/s, until both are whole (the middle of 6 or 7
tries, nearly all within 10 ms of it):

| Sent and named | talia | T3 Code |
| --- | ---: | ---: |
| 1.1 MB and 0.2 MB, as it was | 0.91 s | 0.72 s |
| 0.3 MB and 1.4 MB, the other way round | 0.88 s | 1.07 s |
| 1.7 MB and 1.6 MB, of like size | 1.60 s | 1.60 s |

Now each has about 0.65 MB, together as much as before. **The times and downloads of the thread of pictures from before this change
cannot be compared with later ones**, also not for the same version of an app. Those of the video can.

### What was wrong with scrolling

Before run [52750729478](https://github.com/talialabs/talia/actions/runs/52750729478) two things were not as this page said. **The scroll rows from before cannot be compared with later ones**, not
even for the same version of an app, and "frames a second" from then must not be quoted as how smooth an app is.

- **The wheel on a Mac.** It was to turn every 16 ms, but on GitHub's virtual Mac it took 53 to 63 ms from one turn to the next (the means of eight rounds): 80 to 94 turns in five seconds, unevenly, and
  not 300. An app that moves the page once for each turn could not move it more often than that. Nothing said so. On Linux the wheel went
  by an absolute clock, 62.5 times a second; there too nothing said whether it kept time, and it made up for late turns all at once.
- **What was counted.** On all three setups every picture that differed anywhere in the window counted as a frame, also when the page stood
  still in it, and ended a pause. With the wheel of then, T3 Code had 41 to 52 such pictures a second on a Mac and moved the page 14 to 17 times; talia had 35 to 37
  and moved it 18 to 19 times.

The search for words in a thread scrolls up for two seconds before it is timed. On a Mac that was about 35 turns and is now 120, so **the
Mac's older values of "Words found in the thread of 30,000 items" cannot be compared with later ones** either. On Linux it was 125 turns.

`check.mjs` holds the rule for a movement against kept pictures of both apps, in both recorders; `bench-check.yml` runs it when something here changes.

## What it does not say

- GitHub's Mac is a virtual one with 3 cores and a virtual graphics chip. A real Mac is quicker, and scrolling may differ
  most. Compare the apps within one run and one setup only: each job gets another machine.
- GitHub's Linux machine has no graphics chip: the processor draws, for both apps. On a PC with one both need less of it, and
  not by the same share. Without one talia shows what an agent writes at its end at once, where it else glides up as in T3 Code:
  the Linux rows for an answer that streams have none of that, and with a chip there is a little more to draw.
- The other machine is none: app and server share four cores. What a real one adds, a slow disk or a busy network, is not there.
- Do not compare the memory of a Mac with that of Linux: the two systems count differently.
- After a start T3 Code shows an empty new thread, and talia the thread that was open last.
- While an answer streams, T3 Code keeps your message at the top and talia follows the text. The table has what each needs
  for what it does.
- The graphics chip's load and the use of the battery are not measured.
- A Mac's app with a server on Linux is not measured.
- When you quote a result, name both versions, the date and the machine, and take the rows where talia is slower too.
