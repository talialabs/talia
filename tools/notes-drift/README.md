# notes-drift

The study notes in `docs/upstream/` were read at upstream `5c94125b`. This says how far upstream has moved under each one. Needs Python 3 and the upstream checkout (`scripts/setup-upstream.sh`); it only reads that checkout.

```sh
. scripts/upstream-env.sh
# The table (docs/upstream/drift.md). --notes is the directory with the notes as first written.
python3 tools/notes-drift/drift.py --stamp --out docs/upstream/drift.md   # --stamp: the trust line on each note
# One note with its line numbers moved to the pin; refs whose text changed get "~" and are listed on stderr.
python3 tools/notes-drift/drift.py --remap path/to/note.md > moved.md
```

`--notes` defaults to `~/talia-restart/first-attempt/docs/upstream`. Give the notes as first written: corrected notes cite the new line numbers, and measuring those against the old commit means nothing. After a re-pin, `--old` is the previous pin.

What it cannot see:

- A file named without its path that several upstream files share, when nothing else in the note settles which one (listed per note).
- Bare line numbers, except in the notes listed in `DEFAULT_FILE`.
- New behaviour in files the note never cites. The per-note list of new files only covers directories the note already cites.
- `--remap` moves numbers by the line diff. Check a `~` number by hand, and any number in a sentence whose subject changed.

## The pin's schema

```sh
scripts/heavy tools/notes-drift/schema-dump.sh   # docs/upstream/schema-head-<N>.sql
```

It runs upstream's own migrations into a temporary `HOME` under upstream's Node and dumps the result: statements, migration ledger, seeded rows. Run it again after a re-pin.
