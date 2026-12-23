# talia-json

JSON as `JSON.parse` and `JSON.stringify` read and write it.

## What exists

- Writing: `to_string`, `to_vec`, `append` (into a reused buffer), `to_writer`,
  `to_string_pretty` (2 spaces), `stringify(&Value)`. A serde serializer of its
  own writes straight into the output; no intermediate `Value`. JavaScript
  numbers (`ryu-js`), integers beyond 2^53 as doubles, lone surrogates,
  array-index keys first. serde_json's `RawValue` is written as it is (for a
  crate that enables `raw_value`).
- Reading: `parse` (a `Value` as JavaScript holds it), `from_str` / `from_slice`
  (typed; serde_json first, `parse` when it refuses), `parse_lenient` /
  `strip_lenient` (upstream's `fromLenientJson`).
- `SyntaxError::message` is V8's `SyntaxError` message.
- `utf16`: lone surrogates are held as U+10F800..=U+10FFFF, with
  `utf16_units`, `string_from_utf16`, `to_well_formed`.
- `number_to_string` (`String(number)`), `array_index`.
- `canonical_json` and `canonical_digest`: keys in order, for names derived
  from a value.

On a 2 KB row (release) writing takes as long as serde_json, and `parse` about
15% longer than `serde_json::from_str::<Value>`.

## Where upstream shows a parse error

Only Effect's RPC server does: a frame that is not JSON is answered with a
`Defect` holding the `SyntaxError`. Schema decoding of a JSON string
(`Schema.fromJsonString`) replaces the message with "a valid JSON string", and
the other `JSON.parse` calls in `apps/server` and `packages/shared` catch it.

## What differs from JavaScript

- A number too large for a double is read as `null`, not `Infinity`.
- `parse` refuses nesting deeper than 1000 (`MAX_DEPTH`); V8 does not.
- A real character in U+10F800..=U+10FFFF is taken for a lone surrogate.
- `JSON.parse` with a reviver that keeps the digits of unsafe integers
  (webhook templates) has no counterpart yet.

## What surprised us

- V8 says "Unexpected token" rather than "Bad escaped character" when the
  character after a backslash is beyond U+00FF.
- A mismatched literal reports the kind of the offending token: `tru1` is an
  "Unexpected number".

## Proof

`tests/regenerate.sh` records Node's and upstream's answers into `tests/data/`.
