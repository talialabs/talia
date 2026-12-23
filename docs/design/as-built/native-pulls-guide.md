# The review guide tab, line by line against the web app

Upstream: `apps/web/src/components/pullRequest/` at the pin, `PullRequestGuideTab.tsx` and
`guide/`. Ours: `app/src/{pull_guide_view,pull_guide_lines_view}.rs`,
`app/src/app/{pull_guide,pull_guide_lines}.rs`, `client/src/pull_guide.rs`. What exists and how
it works: `native.md`, "The review guide of a pull request".

"same" means the same content and behaviour; sizes and colours are the app's own. Read from the
code and tried with a scripted server; not compared picture against picture.

## PullRequestGuideTab

| Web | Here |
| --- | --- |
| Spinner until the first read | differs: "Loading…" |
| No guide: title, sentence, button, centred | same; wrapped sentences are not centred line by line |
| "Writing a review guide" and its sentence; a failed read says why | same |
| "Could not write a review guide", the settings hint | same |
| "Write guide" / "Try again", "Reading the change..." and disabled while running | same words; differs: no icon or spinner |
| "Technical details", folded, scrolls at its height | same |
| Banner: rewriting / before the latest push / could not rewrite, "Rewrite" | same words; differs: no icon or spinner |
| No button without the right to operate | same |
| Commenting: `inlineComment` and the viewer's `comment` | same |
| A question of a stop and lines go to an agent, the guide kept beside | same |
| "Finish review" opens the review composer; none without a verdict to give | differs: goes to the Summary, where the review is written |
| Tells the page once the tour is on screen (`onTourShown`) | missing: nothing here waits for it |

## GuideTour

| Web | Here |
| --- | --- |
| Rail 16rem beside from 56rem, else folded away | same |
| Rail stays in sight while the stop is scrolled | same: it is a column of its own |
| Content at most 100rem, centred | missing: stays at the left |
| Banner above the stop | same |
| "The diff could not be loaded, so excerpts are missing: …" | same |
| "This change has no files to tour." | same |
| Choosing a stop: read from its top, the folded list closes, the left one counts as read | same |
| "J" and "K", not in a field, menu or dialog | same |
| Diff pages are read until the stop's files are there | same |

## GuideStop

| Web | Here |
| --- | --- |
| "Stop N of M"; narrow: a toggle with a chevron | same |
| Previous and next arrows, disabled at the ends | same |
| "J" "K" caps, gone below 30rem | same |
| Title and summary (markdown), at most 60rem | same |
| Attention: eye, its kind, the note | same |
| Excerpts, then notes; from 90rem the notes in a column of 20rem | same; differs: the column scrolls with the stop, it does not stay |
| "Also in this stop" / "Files in this stop", rows that unfold | same |
| Row: chevron, file sign, path, note, +/- ; unfolded the note goes under | same |
| "Loading the diff..." / "This file is not in the loaded diff." | same; a file without text lines says "There is no text diff of this file." |
| "Questions to consider", each a button; "Ask about this stop" | same |
| Under a line, at the right: "Next: …" with an arrow, else "Finish review" | same |

## GuideRail

| Web | Here |
| --- | --- |
| "N of M read", not in the folded list | same |
| Circle with the number, a check once read | same |
| Title; "Look closely"; the files line | same |
| The shown stop is marked | same |

## GuideNotes and GuideProse

| Web | Here |
| --- | --- |
| "Notes on this stop", "1 note" / "N notes" | same |
| Letter in a circle, title, `file:line`, body (markdown) | same |
| Summary, attention and note bodies as markdown; captions, file notes and questions plain | same |

## GuideExcerpt

| Web | Here |
| --- | --- |
| Caption above | same |
| "Loading path..."; "path lines a-b are not in the loaded diff." with "Open in Code" | same words; the path is not in the code font |
| Head: file name, "removed code, showing N of M diff line(s)", the arrow to Code | same |
| Long lines scroll sideways | same |
| Unchanged lines expand, within one hunk of a file that was and is there | same |
| Old side of an expanded excerpt is rebuilt to fit the slice (`excerptExpansionOldContents`) | differs: the new text alone is attached; numbers of old lines come from the hunk's starts |
| Letters of notes under their lines, with titles | same |
| Waiting comments under their lines, removable | same |
| "+" and a choice of lines open one field under the excerpt | same |
| Draft: `path:line`, "Add to review" and "Ask agent", or "Ask agent" alone, "Cancel" | same |
| Completion of `@` `#` `!` only where a comment can be written | same |
| "Can't comment on that selection" | same |
| What is written survives a new head of the diff | same; also another stop, tab or page |

## GuideFileDiff

| Web | Here |
| --- | --- |
| The whole file's diff, no file head, long lines sideways | same |
| Unchanged lines expand | same |
| Waiting comments and one draft, as above; no notes' letters | same |
| Folding drops the draft | differs: it is kept |

## The header's menu (`PullRequestActionsMenu`)

"Write guide" / "Writing guide..." / "Rewrite guide", the first one going to the tab: the state
is here (`Main::pull_guide_menu`, `load_pull_guide_menu`, `choose_pull_guide_menu`); the line
itself is added when the page's header has its menu.
