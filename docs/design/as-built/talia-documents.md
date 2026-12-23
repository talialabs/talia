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
  seconds, two files at once. Nothing from an archive is used as a path.
- Each document is read in a process of its own (`src/child.rs`), the program
  run again as `__document-text <extension>` with the file on standard input,
  the text or upstream's reason on standard output and upstream's exit status 2
  for a document that is not read again. See "The reading process".
- Limits of our own, from when talia parsed inside the server: a million
  attributes and runs of text among the trees alive at once, a relationship
  target of 64 KB, 100,000 attributes on an element, 32 MiB of note bodies, one stored copy of
  a repeated string, bounded skipped-part notes and `rtf` definitions
  (`src/bounds.rs`), and a million values in a notebook. A notebook nested
  deeper than 1000 gives no text (`talia-json`'s limit). The formulas of one
  OpenDocument file together get the elements of one part, and past that show
  `[Formula left out]`.
- Wired at upload, claim and the answer to a question (`talia-web`), at the
  claim of a launch's first message (`talia-launch`) and of an agent's message
  with files (`talia-mcp`), when a guest's message is stored (`talia-guest`),
  before a turn starts or is steered (`talia-sessions` asks `AttachmentTexts`, which `talia-web` provides), and in
  the `text extracted to:` of the prompt line (`talia-claude`, which the ACP
  and Codex prompts share).
- `tests/it/cases/<kind>.zip`: the inputs of upstream's test and of our
  `tests/upstream/samples.py`, with what upstream's worker says of each.
  `tests/upstream/record.sh <private upstream copy>` records them again.

## The reading process

- Before it reads: no core dump (and not dumpable, so that a core handler
  behind a pipe gets nothing), 30 seconds of processor time for a child whose
  server is gone, and on Linux an address space of 768 MiB beyond what it has
  at its start (upstream: a 192 MB V8 heap, which it says peaks near 270 MiB
  resident). Without the limits it reads nothing.
- Why 768 MiB: what made-up large documents mapped beyond the start, under the
  parsers' own limits: a workbook of 60,000 cells 302 MiB, a Word document at
  the node and attribute limits 241 MiB, a report of 28,000 paragraphs
  172 MiB, a notebook of 330,000 objects 170 MiB, others under 130 MiB.
- macOS takes the limit and does not enforce it: there the time limit and the
  parsers' own limits are all that bounds a document.
- The parent starts it with no environment, `/` as its folder, a process group
  of its own and standard error to nowhere; the child closes every descriptor
  above 2. It is killed, with its group, after 15 seconds, when it writes more
  than 4 MiB, and when the request is dropped. Two at a time.
- What it dies of (memory, a stack, a signal, the time) is a failure that is
  tried again a second later; its refusal and a parser's panic are for good.
- On Linux the program is started as `/proc/self/exe`, so that replacing the
  `talia` file leaves documents readable until the restart.
- `Reader` names the program. A test program that is not `talia` gives its own
  (`tests/it/child.rs`, `talia-web`'s `tests/it/support.rs`).

## Files of guests

What a guest sends with a link goes the same way: `talia-guest` stores the files
and asks `AttachmentTexts` (`service.rs`, `submit`), as upstream extracts when it
stores them. Nothing else in the server parses them; of an image only the first
bytes are compared. A guest's documents share the two places with everybody's, so
while hostile ones run out their 15 seconds, a user's document can stay without
text until its turn starts.
