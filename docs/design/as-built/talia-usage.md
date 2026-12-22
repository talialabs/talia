# talia-usage

The Usage page: `server.getUsageSummary` and `server.refreshUsageRates`
(`usage/UsageService.ts`, `usageAggregation.ts`, `usagePricing.ts`,
`provider/Drivers/claudeUsage.ts`, `codexUsage.ts`,
`provider-pi/src/server/usage.ts`, `provider-opencode/src/server/usage.ts`,
`usage/grokTranscriptUsage.ts`). `UsageFeature::default()` is the real one;
`UsageFeature::new(machine, source)` takes a made-up machine and price list.

- `records.rs` reads a line of Claude's transcripts, `codex.rs` of Codex's
  rollouts (running totals, request ledgers, forks that copy their parent),
  `pi.rs` of Pi's sessions, `grok.rs` of Grok's `updates.jsonl`. `scan.rs`
  keeps what was read by path, size and time, so a second look only reads what
  changed.
- `opencode.rs` reads OpenCode's databases (SQLite, read only, only the fields
  that count) and the message files of its older versions. A database is read
  again when it or its WAL changed; a forked session's copies count once.
- Grok is off in upstream and talia; its configured instances that were turned
  on and allowed are still read, and ask for nothing.
- A Codex account is read from `sessions`, `archived_sessions` and its samples
  folder; a rollout held twice is counted once. A Pi account is read where its
  `--session-dir`, its environment or its `settings.json` say.
- `rates.rs` is LiteLLM's price list with the lookup rules (names with and
  without a maker, `alias_of`, long-context prices, fast mode, one-hour cache
  writes) and the user's own prices. `prices.rs` fetches it once a day over
  HTTPS and saves it in `userdata/usage-model-rates.json`, as upstream does.
- `summary.rs` adds up by day or hour, model and folder.
- An account is read only when the user allowed it (`usageAccess`); the others
  are in `accessRequests`, for which the page asks.

## Proof

`tests/oracle/regenerate.sh` records what upstream's real server answers for a
made-up home, price list and settings in ten windows and filters;
`tests/it/main.rs` compares, with 1e-9 for sums whose order differs.

## Missing

- Muse and Antigravity are neither read nor asked about. Cursor's usage (an
  account call, not files) is not either.
- A changed OpenCode database is read whole again; upstream keeps each row it
  already parsed.
- A Codex request written before its thread's speed was known keeps the normal
  price; upstream looks the speed up in Codex's history.
- What was read is kept in memory only. Upstream saves it, so it still counts
  transcripts deleted before a restart; the first look after a start reads
  everything within the window again.
- `provisional` and `maxStaleMs` always get the full answer, never a quick old
  one; `refreshing` is never set. `physicalSourceId` is not given.
- Some corrections of prices from resellers through the maker's other names,
  and the "ultrafast" tier.
