# talia-contracts and talia-contracts-rpc

Upstream's contracts as Rust types, generated from its Effect schemas by `tools/contracts-export`. Nothing is typed by hand.

| Crate | Holds | Depend on it when |
|---|---|---|
| `talia-contracts` | Ids, orchestration v2 commands, events and projections, settings, server config, provider types, the method name table, and the hand-written base types. | You store, decide or project. |
| `talia-contracts-rpc` | The payload, success and error types only RPC methods carry, and one `Rpc` struct per method. Re-exports `talia-contracts`. | You serve or call RPC methods (git, pull requests, terminals, ...). |

Regenerate with `tools/contracts-export/regenerate.sh`; `--check` fails if the committed output is stale.

## Mapping

| Upstream | Rust |
|---|---|
| `Schema.Struct` | A struct. Unknown keys are ignored. |
| Required key, `NullOr(X)` | `T`, `Option<T>` (written as `null`) |
| `optionalKey(X)` | `Option<T>`, left out when `None` |
| `optional(X)`, `optionalKey(NullOr(X))` | `Option<Option<T>>`: `None` is no key, `Some(None)` is `null` |
| `withDecodingDefault` | `T`, filled with upstream's default when absent |
| A union of structs | An enum chosen by the tag field, then members with that tag in upstream's order. Members over about 192 bytes are boxed. |
| A branded id | A newtype |
| `Schema.Int`, `Schema.Number` | `u64` or `i64`, `Number` |

Write JSON with `talia-json`. To write the form upstream stores (no key for an `undefined` value), wrap the call: `stored::with(|| talia_json::to_string(&value))`.
