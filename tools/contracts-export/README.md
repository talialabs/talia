# contracts-export

Turns upstream's wire contracts into the Rust of `crates/talia-contracts` and `crates/talia-contracts-rpc`.

| Step | Script | Reads | Writes |
|---|---|---|---|
| Export | `export.mjs` | `packages/contracts` of the upstream checkout, run under upstream's Node | `crates/talia-contracts/schema/` |
| Generate | `generate.mjs` | `schema/`, `roots.json` | `src/generated/` of both crates, `crates/talia-contracts-rpc/tests/it/registry.rs` |
| Record | `expect.mjs` (with `samples.mjs`) | the upstream checkout, `schema/`, `verifier/expected` | the test fixtures of both crates |

Everything written is committed, so building and testing talia needs neither Node nor upstream.

## Regenerating

```sh
tools/contracts-export/regenerate.sh           # all three steps
tools/contracts-export/regenerate.sh --check   # fail if the schema or the Rust is out of date
```

It uses the checkout from `scripts/upstream-env.sh` and writes nothing into it. `--check` does not compare the fixtures.

After changing only `generate.mjs`, the second step alone is enough and needs no upstream:

```sh
node tools/contracts-export/generate.mjs crates/talia-contracts/schema \
  crates/talia-contracts/src/generated crates/talia-contracts-rpc/src/generated \
  crates/talia-contracts-rpc/tests/it/registry.rs
```

## Checking

```sh
scripts/heavy cargo nextest run -p talia-contracts -p talia-contracts-rpc
```

- `talia-contracts/tests/it/answer_key.rs`: every command, stored event, projection and shell snapshot of `verifier/expected`. Read as upstream's decoder reads it, it must write what upstream's codec writes; read with `stored::as_written`, it must write the recorded text.
- `talia-contracts-rpc/tests/it/samples.rs`: sample values of every method's payload, success and error type, against what upstream's decoder and encoder made of them.

To check the types against other recordings, write an answer key for them:

```sh
node tools/contracts-export/expect.mjs "$TALIA_UPSTREAM" --answer-key <dir> --out <file>
```

## What goes where

`roots.json` decides it:

- `roots`: schemas exported besides everything the WebSocket RPC group reaches. To export a schema no RPC reaches, add its export name here. `schema/not-exported.txt` lists what is left out.
- `additions`: optional keys of a newer upstream, or of talia itself, that the pinned one lacks, each with the key it follows in upstream's order. The exported schema stays the pin's; only the Rust has them.
- `core`, `coreMethodPrefixes`: these types, the types of these methods and everything they reach go into `talia-contracts`. The rest goes into `talia-contracts-rpc`.

## The schema files

`contracts.schema.json` is JSON Schema 2020-12, every definition in `$defs`, sorted by name. These extra keywords carry what JSON Schema cannot say:

| Keyword | Meaning |
|---|---|
| `x-talia-source` | The upstream file the schema comes from. Decides the Rust module. |
| `x-talia-inline` | Upstream wrote it inline; the name comes from its position. |
| `x-talia-aliases` | Other upstream exports that are this same schema. |
| `x-talia-brand`, `x-talia-brand-of` | A branded type and the named schema it brands. |
| `x-talia-string` | `{trim, nonBlank}`: how the string is trimmed (`unicode`, `ascii`, `cli`) in both directions, and whether a blank one is rejected. |
| `x-talia-pattern-flags` | The flags of `pattern`. |
| `x-talia-template-literal` | A string that upstream checks against a template literal. |
| `x-talia-effect` | One of Effect's own declarations, by id (`effect/schema/DateTimeUtc`, ...). |
| `x-talia-option` | `Schema.Option(X)`: `{"_tag":"Some","value":x}` or `{"_tag":"None"}`. The value is X. |
| `x-talia-non-finite` | A number that may also be the string `"NaN"`, `"Infinity"` or `"-Infinity"`. |
| `x-talia-undefined-or` | On an optional property: the key may also be `null`, which is how upstream writes a key whose value is `undefined`. |
| `x-talia-undefined` | A `null` that stands for `undefined` (a `Void` success, for instance). |
| `default` | What upstream's decoder fills in when the key is absent. |
| `x-talia-may-be-unset` | On a property with a `default`: upstream's writer may leave the key unset, and then none is written. |
| `x-talia-null-as-default` | `null` reads as the absent key does. |
| `x-talia-null-reads` | `null` reads as this value. |
| `x-talia-lenient` | `ForwardCompatibleOptional`, `ForwardCompatibleNullable` or `OmittedWhenNull`: a value that does not decode reads as absent or null. |
| `x-talia-omitted-when-null` | `OmittedWhenNull`: null is written as an absent key. |
| `x-talia-forward-compatible` | `"array"`: elements that do not decode are dropped. `{"union": tag}`: a member with an unknown tag decodes to a placeholder that cannot be encoded. |
| `x-talia-drops-unknown` | An array upstream filters after decoding: elements with a tag it does not know go. Says where the tag sits. |
| `x-talia-decode-lenient` | Upstream's decoder accepts more than the schema says. The schema is what upstream sends. |
| `x-talia-compact-wire` | The type also has a compact wire form, which is not described. |

The other files:

| File | What |
|---|---|
| `surface.json` | Every method (stream or not, payload, success and error type, scope), every command type and every event type. For readers outside these crates. Scopes are those of contracts' `CLIENT_GUARDED_RPC_SCOPES`; upstream's server has the full table, so most are `null` here. |
| `rpc.json` | The methods of `WsRpcGroup` in upstream's order, as the generator reads them. A stream's success is the type of one item. The error is the method's own together with the stream's and the middleware's. |
| `aliases.json` | Exports that are one of Effect's own schemas under another name (`IsoDateTime` is `Schema.String`). |
| `upstream.json` | The upstream commit and the Effect and Node versions of the export. |
| `not-exported.txt` | The schemas `packages/contracts` exports that nothing reaches. |
| `export-warnings.txt` | Nodes the exporter could not describe. Empty; treat a new line as a bug. |
| `generation-report.txt` | Written by the generator: where the Rust is looser than the schema. |

## Where the generator is told things

Most of the Rust follows from the schema. What does not is in tables at the top of `generate.mjs`: the rewrites of old data that upstream's decoder performs (`LEGACY`, implemented by hand in `talia-contracts/src/legacy.rs`), unions a struct stands for (`STANDS_FOR`), and keys upstream writes although its decoder does not require them (`ALWAYS_WRITTEN`). Each entry is checked against the schema, so one that upstream has made obsolete fails the run.

## Why the export walks the codec AST

Effect's `OpenRpc.fromRpcGroup` runs on upstream's `WsRpcGroup`, but its output is not enough to generate types from:

- Only a few dozen schemas are named; everything else is inlined at each use.
- Brands are gone, so `ThreadId`, `ProjectId` and every other id are the same node.
- Decoding defaults are not recorded.
- The forward-compatible wrappers and the `ParsedJson` declarations come out as `unknown`.

So `export.mjs` uses the function underneath it, `toCodecJsonAST` (what `Schema.toCodecJson` calls), and walks the result itself. That AST is what upstream's encoder runs, so the export describes the real wire form. On top of the walk it:

- names each schema after the upstream export that holds it, and gives inline schemas a name from where they sit (`OrchestrationV2Run` + `output` → `OrchestrationV2RunOutput`);
- patches `Schema.brand` in memory, in its own process only, so that the brand lands in the AST;
- reads each decoding default by running upstream's own decoder on an object without that key.

typify was tried instead of `generate.mjs` and dropped: it folds "optional" and "nullable" into one `Option`, and upstream sends both for the same field.
