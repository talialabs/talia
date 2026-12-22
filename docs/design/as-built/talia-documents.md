# talia-documents

The text of an attached document, written beside the file for the agent to
read, as upstream's `documentTextWorker.ts` and `DocumentText.ts` do.

## What exists

- `docx`: paragraphs, tables, headings, footnotes, Office Math, symbol fonts,
  hidden text, and upstream's note when parts were left out.
- `xlsx`: sheets in workbook order, tab-separated cells, shared and inline
  strings, a number's format and date system beside it.
- `pptx`: slides in presentation order, tables, picture descriptions, speaker
  notes.
- `odt`, `ods`, `odp`: styles that hide, raise or re-font a run, hidden
  layers and sections, notes, form controls, drawing descriptions, sheets and
  slides with notes, and in `odt` and `odp` the MathML of formulas.
- `rtf`: code pages of the document and its fonts, hidden and deleted text,
  tables, footnotes, symbol fonts, drop-down form fields.
- `ipynb`: each cell's source and outputs; saved terminal output with its
  escapes stripped, progress bars collapsed and cursor edits replayed.
- `epub`: the chapters of the spine, with their fallbacks; XHTML lists, code
  blocks and tables whose cells span rows; what a book hides; `epub:switch`,
  note references, ruby, picture descriptions, task boxes, SVG labels, HTML's
  named characters and MathML as one line (`src/entities.rs` is made from
  upstream's `character-entities` by `tests/upstream/entities.mjs`).
- A ZIP reader and an XML parser of our own, so that entry checks and XML errors
  are the ones `yauzl` and `saxes` give; no DTD is processed.
- Upstream's limits: 16 MiB a file, 2048 entries, compression ratio, 32 MiB
  expanded, depth 128, 200,000 nodes, 1,000,000 characters of output, 15
  seconds, two files at once. Parsing runs on the blocking pool and stops when
  its time is up. Nothing from an archive is used as a path.
- Limits of our own, because talia parses inside the server where upstream has
  a child with a 192 MB heap: a million attributes and runs of text among the
  trees alive at once, a relationship target of 64 KB,
  100,000 attributes on an element, 32 MiB of note bodies, one stored copy of
  a repeated string, bounded skipped-part notes and `rtf` definitions
  (`src/bounds.rs`), and a million values in a notebook. A notebook nested
  deeper than 1000 gives no text (`talia-json`'s limit). The formulas of one
  OpenDocument file together get the elements of one part, and past that show
  `[Formula left out]`.
- Wired at upload, claim and the answer to a question (`talia-web`), before a
  turn starts or is steered (`talia-sessions` asks `AttachmentTexts`, which
  `talia-web` provides), and in the
  `text extracted to:` of the prompt line (`talia-claude`, which the ACP and
  Codex prompts share).
- `tests/it/cases/<kind>.zip`: the inputs of upstream's test and of our
  `tests/upstream/samples.py`, with what upstream's worker says of each.
  `tests/upstream/record.sh <private upstream copy>` records them again.

## What is missing

- The child process with a memory limit that upstream parses in. The limits
  above bound what we know of; an allocation past them would end the server and
  every agent in it.
- Upstream also extracts for attachments made by the MCP tools and guest
  shares. talia does not, so such a file has no text until it is attached to a
  message of a turn.
