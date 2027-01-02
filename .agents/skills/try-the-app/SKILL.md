---
name: try-the-app
description: Try talia's desktop app on this machine without building it, with invented threads and without a screen. Use for a picture of a page or a change (light, dark, narrow), to press through a flow, to try something on a slow or cut line, or when somebody says "show me" about the app.
---

# Try the app

GitHub builds the app and its server for every pull request that changes the app, and for `main` about every four hours. Take
that build: one here needs more disk than there is. The scripts lie beside this file. They need `gh`, `node`, `zstd` and a C compiler.

## What must not happen

- **Never the user's own talia or T3 Code:** not `~/.talia`, not `~/.t3`, not `~/.local/share/talia-desktop`, not a server that runs. The
  app reads what is in `HOME`, so never start it without a temporary one, not even for a picture. `run.mjs` sees to that, and to ports of its own.
- **Nothing private in a picture:** the repository is public. Scenes and `run.mjs` have invented data only. Do not add real threads, and
  look at each picture before you put it anywhere.
- **Stop only what you started:** `node $S/run.mjs "$T" --stop` ends what belongs to your folder and nothing else. Never `pkill`.
- Do not run the build of a stranger's pull request or of an `agent/` branch. `get` refuses both.

## 1. Get it

From the top of a checkout, in one shell. When each command is a new shell for you, write the path of `$T` down and set `T`, `S` and, further down, `draw`, `started` and `ask` again in each.

```sh
T=$(mktemp -d) S=.agents/skills/try-the-app
$S/get "$T" main        # or the number of a pull request
```

It takes about a minute, needs 1.2 GB, and says which commit it is. What `main` got since then: `git fetch && git log --oneline $(cat "$T/commit")..origin/main -- native crates`.
If that matters, take the pull request that brought it in: its build has the `main` of its time too. Your own change: push it, and wait for the job "Build app and its tests".

## 2. A picture of a scene

A scene is one state of the app with invented data, drawn without a window or a server. There are about 1,500.

```sh
draw() { env -i HOME="$T/home" PATH=/usr/bin:/bin "$T/talia-native" "$@"; }
draw --list-scenes | grep settings
draw --snap "$T/light.png" --scene light --settle --size 1360x860 --scale 1
draw --snap "$T/dark.png" --scene dark --settle --size 1360x860 --scale 1
draw --snap "$T/narrow.png" --scene light --settle --size 400x860 --scale 1
```

- Look at every picture yourself, with the tool that reads files. The lines that begin with `rune:` are no faults.
- Run it from the top of a checkout that has the commit in `$T/commit`: this build reads the names of the server's calls there. "Which the server
  does not have" for a call that exists means that your checkout is older than the build.
- Many scenes have a dark one, `<name>-dark`. Where there is none, use step 3 with `--dark`: `--theme` does not change a scene that has a colour of its own.
- `settings-home` is the first page of the settings, `settings-<page>` the others. `--scale 2` is as sharp as a Mac, `--at 1` draws a second later, when what fades in is there.
- Your change needs a scene of its own? One entry in the `*_scenes.rs` of its part (`native/crates/app/src/`, all are listed in `scenes.rs`).

## 3. The app with a real server

`run.mjs` starts the server with three invented projects, eight threads and a scripted Claude, and the app connected to it, without a window.
It stays until you stop it, so start it in the background:

```sh
node $S/run.mjs "$T" > "$T/run.log" 2>&1 &
started() { timeout 60 sh -c "until sleep 1 && grep -E '^(ready|stops)' '$T/run.log'; do :; done"; }
started                                                      # about 15 seconds; "stops" says why it did not start
ask() { node $S/ask.mjs "$T" "$@"; }
ask wait '{"text":"All 14 tests","timeout":20}'
ask buttons                                                  # what can be pressed: key, role, words, place
ask input '{"type":"tap","key":"open-settings"}'
ask wait '{"text":"Keybindings","idle":true,"timeout":5}'      # the words are there, and nothing moves any more
ask snap "{\"path\":\"$T/settings.png\"}"
node $S/run.mjs "$T" --stop                                  # ends the app and the server, deletes both homes
```

Options of `run.mjs`: `--dark`, `--size 400x860`, `--thread tides` (which one is open; `run.log` lists them). After 30 minutes it ends by itself.

| To | |
| --- | --- |
| press, also by place, or with the right button | `ask input '{"type":"tap","key":"approve"}'`, `'{"type":"tap","x":540,"y":692}'`, `'{"type":"secondary-click","key":"fog"}'` |
| type into what has the keyboard | `ask input '{"type":"type","text":"Hello"}'` |
| a key | `ask input '{"type":"key","name":"Enter"}'`, `Escape`, `ArrowDown`; `'{"type":"key","name":"k","cmd":true}'` is ⌘K, or Ctrl+K on Linux |
| scroll | `ask input '{"type":"wheel","x":700,"y":400,"dy":-600}'` |
| wait for words, for rest, or both | `ask wait '{"text":"…","timeout":10}'`, `ask wait '{"idle":true,"timeout":5}'` |
| change the window | `ask window.resize '{"width":400,"height":860}'`, `ask window.appearance '{"scheme":"dark"}'` |

A key that several things have needs more of its path: `"tides/card"`. Before a picture wait for the words and for
rest, or it shows a page half faded in. A thread that works never rests: there wait for the words, then a second. `snap` writes no picture over one that is there: take a new name.

The time stands still in it (ages do not move) unless you start it with `--clock`, and the agent answers only what `native/looks/turns.mjs` has for it.

## 4. A slow line, or none

```sh
node $S/run.mjs "$T" --slow 400:40 > "$T/run.log" 2>&1 &     # 400 ms there and back, 40 kB a second for everything together
started
kill -USR1 $(cat "$T/pid")                                   # cuts the line; once more gives it back
```

A cut line is seen at a thread that works (`--thread buoys`): one at rest has no mark, as in the web app.
The notice comes two seconds after the cut, and only with `--clock`: without it the time stands still in the app.

The server still is on this machine. What the app does over SSH, over Talia Connect or with an older server is not tried by this: there are tests with
a stand-in for each (`native/crates/app/tests/it/`: `ssh*`, `connect*`, `updates*`), and scenes. Real numbers come from `bench/apps`, on GitHub.

## 5. Clean up

```sh
node $S/run.mjs "$T" --stop        # also when you did it before
rm -r "${T:?}"        # first copy the pictures you want to show out of it
```

## What this cannot show

A Mac (`gh workflow run native.yml -R talialabs/talia --ref <branch>` makes pictures there, artifact `talia-mac-pictures`), the system's own menus
and dialogs, a page in a browser tab, how smooth it feels. The web app: `scripts/acceptance`. Say in the pull request what you did not see.
