# contracts-export

Turns upstream's wire contracts into the Rust types of `crates/talia-contracts`, in two steps:

| Step | Script | Reads | Writes |
|---|---|---|---|
| Export | `export.mjs` | `packages/contracts` of the upstream checkout, run under upstream's Node | `crates/talia-contracts/schema/` |
| Generate | `generate.mjs` | `crates/talia-contracts/schema/` | `crates/talia-contracts/src/generated/` |

Both outputs are committed, so building talia never needs Node or upstream.

## Regenerating

```sh
tools/contracts-export/regenerate.sh           # both steps
tools/contracts-export/regenerate.sh --check   # fail if the committed files are out of date
```

It uses the checkout from `scripts/upstream-env.sh` and writes nothing into it. After changing only `generate.mjs`, the second step alone is enough and needs no upstream:

```sh
node tools/contracts-export/generate.mjs crates/talia-contracts/schema crates/talia-contracts/src/generated
```

Then run the crate's tests. `tests/verifier_round_trip.rs` is the check that matters: it round-trips the whole answer key through the generated types.

To export a schema that no RPC reaches, add its export name to `roots.json`. `schema/not-exported.txt` lists what is left out.

## Why the export walks the codec AST

Effect ships `OpenRpc.fromRpcGroup`, and it does run on upstream's `WsRpcGroup` (275 methods, about a second). Its output is not enough to generate types from:

- Only 36 schemas are named. Everything else is inlined anonymously at each use, 8.6 MB in all.
- Brands are gone. `Schema.brand` keeps the AST of the schema it brands, so `ThreadId`, `ProjectId` and every other id are the same node.
- Decoding defaults are not recorded.
- The forward-compatible wrappers and the `ParsedJson` declarations come out as `unknown`.

So `export.mjs` uses the function underneath it, `toCodecJsonAST` (what `Schema.toCodecJson` calls), and walks the result itself. That AST is what upstream's encoder runs, so the export describes the real wire form, not a reading of the TypeScript source. On top of the walk it:

- names each schema after the upstream export that holds it, and gives inline schemas a name from where they sit (`OrchestrationV2Run` + `output` → `OrchestrationV2RunOutput`);
- patches `Schema.brand` in memory, for its own process only, so that the brand lands in the AST;
- reads each decoding default by running upstream's own decoder on an object without that key.

## The schema files

`contracts.schema.json` is JSON Schema 2020-12. Every definition is in `$defs`, sorted by name. Standard keywords mean what they always mean; these extra ones carry what JSON Schema cannot say:

| Keyword | Meaning |
|---|---|
| `x-talia-source` | The upstream file the schema comes from. Decides the Rust module. |
| `x-talia-inline` | Upstream wrote it inline; the name is derived from its position. |
| `x-talia-aliases` | Other upstream exports that are this same schema. |
| `x-talia-brand`, `x-talia-brand-of` | A branded type and the named schema it brands. |
| `x-talia-string` | `{trim, nonBlank}`: how the string is trimmed (`unicode`, `ascii`, `cli`) in both directions, and whether a blank one is rejected. |
| `x-talia-effect` | One of Effect's own declarations, by its id (`effect/schema/DateTimeUtc`, ...). |
| `x-talia-option` | `Schema.Option(X)`: `{"_tag":"Some","value":x}` or `{"_tag":"None"}`. The value is X. |
| `x-talia-non-finite` | A number that may also be the string `"NaN"`, `"Infinity"` or `"-Infinity"`. |
| `x-talia-undefined-or` | On an optional property: the key may also be present with `null`, which is how upstream writes a key whose value is `undefined`. |
| `x-talia-undefined` | A `null` that stands for `undefined` (a `Void` success, for instance). |
| `default` | The value upstream's decoder fills in when the key is absent. |
| `x-talia-lenient` | `ForwardCompatibleOptional`, `ForwardCompatibleNullable` or `OmittedWhenNull`: a value that does not decode reads as absent or null. |
| `x-talia-omitted-when-null` | `OmittedWhenNull`: null is written as an absent key. |
| `x-talia-forward-compatible` | `"array"`: elements that do not decode are dropped. `{"union": tag}`: a member with an unknown tag decodes to a placeholder that cannot be encoded. |
| `x-talia-compact-wire` | The type also has a compact wire form that is not described. |
| `x-talia-decode-lenient` | Upstream's decoder accepts more than the schema says (it decodes from a looser source schema). The schema is what upstream sends. |
| `x-talia-template-literal` | A string that upstream checks against a template literal. |

The other files:

| File | What |
|---|---|
| `rpc.json` | Every method of `WsRpcGroup` in upstream's order, with the names of its payload, success and error schemas. A stream's success is the type of one item. The error is the method's own error together with the stream's and the middleware's. |
| `aliases.json` | Exports that are one of Effect's own schemas under another name (`IsoDateTime` is `Schema.String`). |
| `upstream.json` | The upstream commit and the Effect and Node versions of the export. |
| `not-exported.txt` | The schemas `packages/contracts` exports that nothing reaches. |
| `export-warnings.txt` | Nodes the exporter could not describe. Empty today; treat a new line as a bug. |
| `generation-report.txt` | Written by the second step: where the Rust is looser than the schema. |

## Why not typify

typify 0.10.2 was tried on the exported schema first:

- On the whole schema it panics (`Failed to make unique variant names for [#,!]`, the enum `PullRequestReferenceSigil`).
- On the 493 definitions the answer key uses it writes 87,000 lines, against 49,000 from `generate.mjs` for all 2,463.
- It reads `anyOf` as "any combination" and emits a struct of flattened options. With every `anyOf` rewritten to `oneOf` it emits enums, and the round-trip test then passes 460/460 commands and 431/431 step commands but 6,620/10,472 stored events, 0/206 projections and 0/164 shell snapshots.
- The failures are keys that are present with `null`. typify folds "optional" and "nullable" into one `Option`, so it cannot keep "absent" and "null" apart, and upstream sends both for the same field.

It also has no place for the `x-talia-*` keywords: whole numbers would be written as `3.0`, and ids would lose their trimming.

`generate.mjs` is about 750 lines and maps each construct as the crate's README describes.
