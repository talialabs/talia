# Native app: reading an answer aloud (row 32)

Compared with the web app at `6deba9acf3` (`apps/web/src/speech/*`, `ReadAloudBar`,
`ReadAloudButton`, `ReadAloudSettingsSection`, `ReadAloudKeyDialog`, `client-runtime/readAloud.ts`,
`shared/readAloud.ts`). Counts: 23 same, 8 differ, 7 missing.

| Part | Web | Native |
| --- | --- | --- |
| Button under a finished answer, gone when the provider is Off | yes | same |
| Read aloud, Stop reading, Resume reading | yes | same |
| While the speech is made, the tip says "Cancel speech generation" | yes | differs: "Stop reading" |
| A failure is also the button's tip | yes | differs: only the notice |
| Bar above the message field while an answer of the thread is read | yes | same |
| Pause and resume, also while the speech is made | yes | same |
| "Preparing to read", "Reading aloud", "Paused" | yes | same |
| Waveform of how loud it is | yes | same, from the server's measured levels; flat for a system voice |
| Speed in the bar | menu | differs: four buttons |
| Stop in the bar | yes | same |
| "Jump to current" when the word is out of view | yes | from any scroll of the user until pressed (also while the word is in view: Rune tells no highlight's place) |
| The thread follows the word | yes | when the word leaves the view, to the middle; the web keeps it in the 20–80 % band and takes up again by itself 3 s after a scroll |
| A video starting on the page pauses the reading | yes | same, and a sound does too (`clips::begin`) |
| The word being said is marked | yes | same |
| What is tinted around it | the whole block | differs: the longest stretch of its line that the answer shows |
| A formula being said is tinted | yes | missing: the mark stays where it was |
| A click on a word, or "read from here", reads from there; the word under the pointer is underlined | yes | missing |
| Another answer's button ends the first reading | yes | same |
| Leaving the thread, or opening the settings, ends it | yes | same |
| A failure is a notice "Could not read aloud" with the reason | yes | same |
| Speed change while reading; a system voice starts again at its word | yes | same |
| A server's speech | one stream, up to 32,000 units | differs: whole pieces of 2,000, one ahead |
| Emoji are said by their CLDR names, not in code | yes | same |
| Formulas are said in words when math is rendered, else as TeX | in the browser | same, the words asked of the server (`/api/voice/synthesis/math`) |
| Key symbols, file names and lines, web addresses, tables, code blocks skipped | yes | same |
| Bare absolute paths in prose said as files; Codex citations as their labels | yes | missing |
| Providers: Off, system voices, Grok, OpenRouter, ElevenLabs | yes | same |
| A local model on an environment, its download | yes | missing |
| The word-timing model | download, cancel, delete | same; deleting asks first, which the web app does not |
| Which environment reads | chosen | differs: the one on the window |
| Asked before answers go to a hosted provider | in the key dialog | differs: a short dialog, no key field |
| Managing the provider's key from this section | key button | same button, with the dictation keys' form (the key is shared) |
| Model and voice | searchable lists, free text where there are none | differs: lists without a search |
| Speed in the settings | menu | same |
| Skip code blocks | "Skip code blocks" | same |
| Preview of the chosen voice; it stops with the settings and with any change | yes | same |
| A preview that fails says why in its row | yes | same |
| The choice is kept on the device | yes | same |
| Keyboard shortcuts | none | same |

## How it is put together

- `client/src/read_aloud/`: `text.rs` (the words for an answer), `emoji.rs` with `emoji_names.txt`,
  `timing.rs` (word times, loudness, the estimate where a provider times nothing), `mark.rs`
  (which words of the answer are marked). Expectations come from upstream's own code:
  `tests/upstream/read_aloud.mjs` and `read_aloud_words.mjs`.
- `app/src/app/read_aloud.rs`: the one reading of a window; `app/src/read_aloud_view.rs`: button,
  bar, meter, marks, settings. Timer: `WakeKey` 257.
- `\(…\)` and `\[…\]` are turned into dollars for the parser while math is rendered.

## Not tried

No real speech service and no sound: every test has a stand-in player and scripted answers. How
the player's position (`Playing::heard`) runs against a real device at another speed is reasoned,
not heard. No picture of the bar was drawn.
