# Your own look for a bot

Three ways, from simple to full. Files: PNG, SVG, GIF or WebP, up to 4 MB each. Drop them into “Change look…”, or drop the whole folder.

## 1. One picture

`anything.svg`. Talia moves it while the bot works and when it needs you: look around, breathe, hop, sway, glitch, or not at all.

A picture that moves by itself (GIF, WebP, APNG, SVG with animation) plays while the bot works and when it needs you. At rest it shows its first frame.

## 2. A picture for each state

| File | When | If it is missing |
| --- | --- | --- |
| `idle` | at rest | needed |
| `working` | works | `idle`, moved by Talia |
| `needs` | needs you | `working`, or `idle` moved by Talia |
| `sleep` | muted, or does not answer | `idle`, dimmed |

`look.json` is optional:

```json
{ "name": "Disc", "motion": "none", "cut": "none" }
```

- `motion`: `look`, `breathe`, `hop`, `sway`, `glitch`, `none`
- `cut`: `none`, `round`, `panel` (slanted, like the logo)

## 3. A pet made for Codex

`pet.json` and its sheet, unchanged: 1536 × 1872 pixels, 8 columns and 9 rows, 192 × 208 for each frame, see-through ground.

| Talia shows | Row of the sheet |
| --- | --- |
| at rest | 1, idle: once, then five seconds still |
| works | 8, running |
| needs you | 7, waiting |
| does not answer | 6, failed: last frame |

The other five rows are not used yet.

## What Talia always adds

- The light around it, in the bot’s colour, and the dot when it needs you.
- Muted is dimmed, no answer is grey.
- An empty border is cut away, so that every look is equally large.
- With “reduce motion” in the system settings everything stands still.
- Pictures are only shown. A script inside an SVG does not run, and nothing is loaded from the internet.

## Rules for something that reads well

It is 26 pixels wide in the sidebar. One shape, few details, a dark or light edge so that it stands out on every theme.

## Not in the mockup, proposed

- A bot may bring its own look in the same format. Talia shows it when you let the bot in; you can still choose another.
- Looks can be passed on as a folder or a zip file.
- Lottie files.
