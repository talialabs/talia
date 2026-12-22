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
  slides with notes.
- `rtf`: code pages of the document and its fonts, hidden and deleted text,
  tables, footnotes, symbol fonts, drop-down form fields.
- A ZIP reader and an XML parser of our own, so that entry checks and XML errors
  are the ones `yauzl` and `saxes` give; no DTD is processed.
- Upstream's limits: 16 MiB a file, 2048 entries, compression ratio, 32 MiB
  expanded, depth 128, 200,000 nodes, 1,000,000 characters of output, 15
  seconds, two files at once. Parsing runs on the blocking pool and stops when
  its time is up. Nothing from an archive is used as a path.
- Wired at upload, claim and the answer to a question (`talia-web`), and in the
  `text extracted to:` of the prompt line (`talia-claude`, which the ACP and
  Codex prompts share).
- `tests/it/cases/<kind>.zip`: the inputs of upstream's test and of our
  `tests/upstream/samples.py`, with what upstream's worker says of each.
  `tests/upstream/record.sh <private upstream copy>` records them again.

## What is missing

- `epub`, `ipynb`.
- Formulas in `odt` and `odp` are left out: they are MathML, which is read with
  `epub` (the two cases are named in `src/recorded.rs`).
- Upstream also extracts when a turn starts, and for attachments made by the MCP
  tools and guest shares. talia does so at upload and claim only, so a file
  stored before this crate, or by another route, has no text.
