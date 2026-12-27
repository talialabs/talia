# schema-ast

Writes upstream's Effect schemas as data for `crates/talia-schema`, and records
what upstream answers for inputs to them.

    tools/schema-ast/regenerate.sh

| File | Output |
|---|---|
| `export.mjs` | `crates/talia-schema/data/schemas.json`, the descriptions |
| `additions.mjs` | adds the keys of a newer upstream (`lib/additions.mjs`) to that file again, without upstream |
| `cases.mjs` | `tests/data/cases.jsonl`, whole decodes and encodes, and `tests/data/functions.jsonl`, each hand-written function |

Nothing is written to the upstream checkout.

## What is exported

The names of `roots`:

- every schema a `packages/contracts` module exports, by its export name;
- `rpc:<method>:payload`, `:success`, `:error` (the stream's item for a stream);
- `http:<group>.<endpoint>:params`, `:headers`, `:query`,
  `:payload:<contentType>`;
- `mcp:<tool>:parameters`, as `McpHttpServer` advertises and decodes it.

Contract, RPC and MCP schemas are the `toCodecJson` form.

## When upstream changes

The export stops, naming what it does not know: a new node kind, check or
declaration, or a hand-written function whose source changed. A function is
recognised by a hash of its source (`lib/functions.mjs`): port it to
`check.rs` or `transform.rs`, give it inputs in `lib/inputs.mjs`, add the hash.
The files behind the compact wire forms are hashed whole.

## Format

    {"effect": version, "nodes": [node, ...], "roots": {name: [decode, encode, options?]}}

`decode` and `encode` are node numbers: the schema and its flip. `options` has
`a` (report every failure) and `x` (refuse excess properties). Equal nodes are
merged, so recursion is a number that points back.

A node has a kind `t`, `e` (Effect's `getExpected`), and as they apply:

| Field | Meaning |
|---|---|
| `m` | annotated message |
| `o`, `mk` | may be absent; message for a missing key |
| `c`, `ec` | checks on the output; on the input |
| `n` | `[[transformation or null, node], ...]`, Effect's encoding chain, outermost first |

| `t` | Fields |
|---|---|
| `string` `number` `boolean` `null` `undefined` `void` `never` `unknown` `any` | |
| `literal` | `v` |
| `objects` | `p`: `[[name, node]]`; `x`: index signatures `{k?, f?, v}` (key decoder, key filter, value) |
| `arrays` | `el`, `r`: elements and rest |
| `union` | `u`; `one` for `oneOf` |
| `suspend` | `to` |
| `template` | `parts`: `{l: text}` or `{n: node}` |
| `declaration` | `d`: `class` (`s`: sentinel `[key, literal]` pairs), `json`, `option` and `redacted` (`tp`), `dateTime`, `duration`, `bytes`, `unknownMember`, `anything` |

A check is `{k, e, m?, a?}` (`a`: stops the checks after it): a built-in one
with its parameters, `group` with `of`, or `custom` with the predicate's name
`f` and parameters. A transformation is `{f, m?, ...parameters}` (`m`: also runs
for a missing value). A constant is JSON, with `{"$": "undefined" | "number" |
"some" | "none" | "dateTime" | "duration", "v"?}` for what JSON cannot say.
