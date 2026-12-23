# talia-limit-sources

The usage limit sources of the settings (`usageLimitSources`,
`UsageLimitSources.ts`): a CLIProxyAPI hub (`hub.rs`) or an address that
answers with the accounts itself (`own.rs`). Ported by T96, finished here.

## What it does

`lib.rs` reads the sources at start, when their settings change, at the
interval of the background activity profile when the background policy asks
for provider work (`talia_kernel::BackgroundWork`; a hub at most every five
minutes) and on `server.refreshProviders`; sends
`usageLimitSourcesUpdated` (and `checkStampsUpdated` to who asked for that);
redeems a hub account's banked reset; and says which drivers have limits, for
the usage limits command (`talia_app::LimitSources`). An account that is
refused keeps its last good reading.

For a turn that hit a limit behind a hub and was not told when it ends
(`UsageLimitResetFallback`, `talia_kernel::HubResets`) the hub at the
instance's address is read again, for five seconds at most, and the first
reset among the accounts it gives the model to is returned (`reset.rs`).

## The key

A source's key reaches the crate in the settings the secret store filled in,
or is read through `SecretReader` when the settings name a secret provider for
it: at each read and redemption, from what the reader holds. A secret that
cannot be read, or reads empty, is said as upstream says it, and nothing is
sent.
It goes to the source's own address as a bearer token (`fetch.rs`), with no
redirect followed, with the headers upstream's Node sends; a packed answer is
unpacked and may not grow past the limit on an answer. Errors are talia's own
words, at most with a status or the
name of a failure; nothing an answer held is logged. The hub puts the
accounts' tokens into the calls passed on: talia never sees one.

## Differences and what is missing

- Over https Node also offers `br`; talia offers `gzip` and `deflate`. The
  trace headers upstream's HTTP client adds are not sent.
- Neither talia nor upstream caps how many accounts a hub may name.
- A certificate that is not trusted is told in words that do not name
  `NODE_EXTRA_CA_CERTS`, which talia does not read.

## Proof

`tests/oracle/resets.mjs` records upstream's `hubPoolResetAt` on 23 made-up
pools; `reset.rs` is asked the same. `tests/oracle/sources.mjs` records what upstream's server says of a made-up hub
and addresses, the requests it sends them and the answers of eleven
redemptions; `tests/it/sources.rs` plays the same to talia and compares. The
walk step "the limits of a hub" saves a hub in the web app and reads its limits
on the Usage page.

Surprised: upstream writes `"models": null` where a kept reading has no model
list, and Node refuses to fetch from port 1 at all, which says nothing of a hub
that is away.
