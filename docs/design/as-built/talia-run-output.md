# talia-run-output

A turn's declared result (upstream's `orchestration-v2/runOutput.ts`): which
JSON Schemas are taken (`schema_problem`), which messages can be asked for one
(`request_problem`) and what of a submitted value does not fit (`check`).

A rejection quotes Effect's decoder, so `import.rs` is Effect's JSON Schema
import and `decode.rs` its parser with `errors: "all"` and its default
formatter. A refused schema is never explained, so the import only says yes or
no. Patterns are refused upstream too.

`tests/upstream/record.sh` runs upstream's own functions over schemas written
by hand and made from a seed; `TALIA_SEED` and `TALIA_CASES` make more. 120,000
of a second seed matched once.

Not the same: a number too large for a double reaches the check as `null`
(`talia_json::parse`), so it is told "Expected number" where upstream says
"Expected a finite number"; a schema nested deeper than 192 is refused.
