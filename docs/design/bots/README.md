# Bots: the mockup

Clickable pages of how bots could look in the native app. This is a design, nothing here is built. A bot is a permanent agent with one job, its own memory and one conversation that never ends, which may come to you by itself. All names, threads and messages in the pages are made up.

![Bots in the sidebar](pictures/looks-sidebar.webp)

## Look at it

Open the files in a browser; they need nothing else.

- [bot-icons.html](bot-icons.html): the newest. The app with bots in it, the six looks, the window for changing a look, and bringing your own.
- [index.html](index.html): the first round, with an older look of the bots. The way from a badge to an answer and back, every state (first start, adding a bot, muted, offline, one to ten bots, narrow, phone, light), the building blocks of a bot's page, and what talia would need.
- [look-format.md](look-format.md): the files somebody makes for a look of their own.

## Decided

- Six looks come with the app: anime girls, cloaks, flames, signs, eyes, black balls. Each bot can have another one.
- Anyone can bring their own picture and animations.
- A bot's own page is in the right panel, as a tab. For the bot with the tasks it is the list that says where each task came from.

![The six looks](pictures/looks-all.webp)
![What a look says](pictures/looks-states.webp)
![Changing a look](pictures/looks-change.webp)
![Bringing your own](pictures/looks-your-own.webp)
![A bot's conversation and its page](pictures/mia-dark.webp)

## Not decided, and not in the pages yet

- Whether the row is always there. The newest idea: one small button for all bots, and a bot's face beside it only while it needs you or works for you.
- "Turn into a bot" for a thread that lives long, and two settings for each bot: may it come to you, may other agents ask it.
- How a bot remembers over months, and its page "Memory".
- Which look a new bot begins with (the pages use anime girls).
- A place to connect services, and a bot that draws its own screen.
- In the pages a bot is added by the address of a running program. If talia runs the bots' scripts itself, one picks or makes a bot instead.

## Known faults

- A row of mixed looks is less of a family than one look for all.
- Detailed pictures are hard to read at 26 pixels.
- Codex pets were tried only with a ghost drawn for this, not with a real one.
- Nobody has looked at the pages on a real phone.

## Change it

`node docs/design/bots/src/packs-build.cjs` writes `bot-icons.html` from `src/` and `samples/`. `index.html` is kept as it was built: the shared sources have moved on since. The icons and themes in `src/data.gen.json` are the native app's of 24 December. The font is Archivo ([licence](src/archivo-LICENSE.txt)).
