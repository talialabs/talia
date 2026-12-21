# talia-schema

Upstream's Effect schemas as data, and an interpreter that answers as Effect
4.2.0 does: the same decoded value, or the same failure text.

    let found = talia_schema::schema("rpc:server.updateSettings:payload")?;
    let value = found.decode(&input)?;          // Err(SchemaError): issue() and message()
    let wire = found.encode(&value)?;

## What exists

- `tools/schema-ast` writes 3101 names over 12708 nodes
  (`data/schemas.json`, 1.8 MB): contract exports, `rpc:`, `http:` and `mcp:`.
  Its README has the names and the format.
- Decoding and encoding with Effect's union candidate selection, excess
  properties, optional and `undefined`, order of checks, first failure or all,
  and `SchemaIssue.defaultFormatter`'s text.
- The compact wire forms (`compactIds`, `compactShell`) and the sparse settings
  envelope, which upstream does as transformations.
- Regular expressions run in `regress`; JSON, strings and dates are
  `talia-json`'s and `talia-prims`'.

## What upstream's schemas use

- Nodes: Objects, Union, Literal, Arrays, String, Declaration, Boolean, Number,
  Unknown, Suspend, Undefined, Null, Never, Void, Any, one TemplateLiteral.
  No `oneOf` union and no annotated `message` anywhere.
- Declarations: class, option, json, dateTime, anything, redacted,
  unknownMember, duration, bytes.
- Built-in checks: maxLength, int, pattern, minLength, between, atLeast,
  atMost, greaterThan, finite, trimmed, maxProperties, maxCodePoints,
  lessThan, UUID.
- 49 hand-written predicates (`Predicate` in `check.rs`) and 71 transformations
  (`Transform` in `transform.rs`), all with a Rust version. The most used are
  `nonBlank`, `unknownArguments` and `noHoles`; `trim`, `default` and
  `dropUndefinedItems`.

## The decoded form

Plain JSON. `undefined` is an absent property; a `DateTime` is ISO text, a
`Duration` milliseconds, bytes base64, an `Option` `{_tag, value}`, a redacted
value the value, a non-finite number its wire text. A schema's error class
keeps its fields.

## Proof

`cargo test -p talia-schema`, no Node:

- 11475 decodes and 1131 encodes of 831 schemas, all equal to upstream's,
  values with their key order and failures with their text. Every RPC payload,
  HTTP request part and MCP tool schema is among them; contract exports are
  sampled.
- 1828 runs of single predicates and transformations against upstream's own
  functions.

`tools/schema-ast/regenerate.sh` writes the data again, identically for the
same pin.

## Where talia differs

- An explicit `undefined` cannot be said. Decoding `null` into an optional
  property drops it, and encoding then leaves it out where upstream, holding
  the `undefined`, writes `null`. Both decode the same.
- Recursive schemas stop at 512 levels with talia's own message; a value nested
  more than 32 deep is decoded on a thread with a larger stack.
- Dates without a zone, and the few `Date.parse` reads as local, are read as
  by a server in UTC.
- Strings must be parsed by `talia-json`, which keeps lone surrogates. A number
  too large for a double is `null`, as it says.

## What is missing or unproven

- Recorded inputs are JSON of up to about 16 KB, mostly under 1.2 KB. Not
  recorded failing: the accessibility tree's node limit, the 16 MB
  `serializedSizeAtMost`, `dropUnknownMembers`.
- Some cross-field predicates and settings transformations have few cases.
- The guest and MCP OAuth routes decode with the schema itself, not its JSON
  form; only the JSON form is exported. They do not show the text.
- Schemas for what the server reads from other services are not exported.
- Encode failures are compared only where a valid value gives one.
- Nothing is measured for speed.

## What surprised us

- Which union members are tried, and so which show in the message, is decided
  by literal "sentinel" properties before any member runs.
- `catchDecoding` makes a member opaque to that choice.
- `ForwardCompatible*` keeps its inner schema inside a closure; the exporter
  pins it while loading upstream.
- MCP tools decode a bag of unknown keys first, then the struct, and report
  every failure.
- `toCodecJson` turns non-finite numbers into strings and `undefined` into
  `null`.
