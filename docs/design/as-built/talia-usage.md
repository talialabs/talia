# talia-usage

The Usage page: `server.getUsageSummary` and `server.refreshUsageRates`
(`usage/UsageService.ts`, `usageAggregation.ts`, `usagePricing.ts`,
`provider/Drivers/claudeUsage.ts`, `codexUsage.ts`,
`provider-pi/src/server/usage.ts`, `provider-opencode/src/server/usage.ts`,
`usage/grokTranscriptUsage.ts`, `provider-muse/src/server/usage.ts`,
`provider/Drivers/antigravityUsageReader.ts`). `UsageFeature::default()` is the real one;
`UsageFeature::new(machine, source)` takes a made-up machine and price list.

- `records.rs` reads a line of Claude's transcripts, `codex.rs` of Codex's
  rollouts (running totals, request ledgers, forks that copy their parent),
  `pi.rs` of Pi's sessions, `grok.rs` of Grok's `updates.jsonl`. `scan.rs`
  keeps what was read by path, size and time, so a second look only reads what
  changed, and a transcript that grew is read from where it stopped (checked by
  the file's identity and its last 64 bytes; kept in memory, so after a restart
  a grown one is read whole once).
- `opencode.rs` reads OpenCode's databases (SQLite, read only, only the fields
  that count) and the message files of its older versions. A database is read
  again when it or its WAL changed, and of it only the rows whose length, time
  of change or id did; a forked session's copies count once.
- `muse.rs` reads Muse's `session.jsonl`. Where they are only Muse says: an
  instance that is on has its `muse serve` started read only and asked for
  `museHome`, once; a Muse that does not answer is asked again after 30 s. The
  answer is saved under a hash of the command and its variables. Only a request
  with `awaitRefresh` waits for it; others say `refreshing`.
- `antigravity.rs` reads the protocol buffers in Antigravity's conversation
  databases (the programs' folders, `ANTIGRAVITY_DATA_DIR`, and the profiles
  talia keeps in `userdata/providers/antigravity`). Requests that share an id
  are one across all databases, and a model known by number in one is named by
  another. A deleted database still counts.
- `store.rs` saves what was read in `userdata/usage-scan-cache-v21.json` and
  `usage-antigravity-cache-v1.json`, laid out as upstream's, so a deleted
  transcript still counts after a restart and upstream's files can be copied in.
  `usageHistoryRetentionDays` forgets the saved usage of files written to
  before then. A folder that is gone keeps its path and volume id.
  It is written two seconds after an answer, and as the server stops. A file
  that cannot be read whole is kept as `<name>.unreadable`, and then the saved
  windows do not count as read. Upstream's `.changes` file is read, and
  removed once talia has written the whole file.
- A `provisional` request is answered from what was saved, marked `refreshing`,
  where every transcript folder was read for the window before. Before the
  saved scan is read, a daily one gets the answer an earlier run gave
  (`summaries.rs`, `usage-summary-cache-v1.json`, the last six, keyed and
  guarded as upstream's), and the scan is read meanwhile.
- Grok is off in upstream and talia; its configured instances that were turned
  on and allowed are still read, and ask for nothing.
- A Codex account is read from `sessions`, `archived_sessions` and its samples
  folder; a rollout held twice is counted once. A Pi account is read where its
  `--session-dir`, its environment or its `settings.json` say.
- `rates.rs` is LiteLLM's price list with the lookup rules (names with and
  without a maker, `alias_of`, also where it corrects a reseller's price,
  long-context prices, fast and ultrafast, one-hour cache writes) and the user's own prices. `prices.rs` fetches it once a day over
  HTTPS and saves it in `userdata/usage-model-rates.json`, as upstream does.
- `summary.rs` adds up by day or hour, model and folder. Every answer adds all
  records again, hundreds of thousands of them, so they are lent and not copied,
  and the place and price of the record before are tried first. Upstream keeps a
  daily sum for each file instead; that needs to know which files share a
  message, and is only worth it if this is too slow again.
- An account is read only when the user allowed it (`usageAccess`); the others
  are in `accessRequests`, for which the page asks.

- A Codex request whose rollout says no speed gets the one of its turn in the
  server's own history (`speeds.rs`, upstream's query), and keeps it.
- An answer that says all there is may be given again within `maxStaleMs`, while
  the question, the settings, the prices and the read transcripts are the same.
- OpenCode's read databases are saved in `userdata/usage-opencode-cache-v1.json`,
  laid out as upstream's, and answer a `provisional` request.
- `physicalSourceId` (`physical.rs`) is given by a server the desktop app
  started (`T3CODE_DESKTOP_HOST_SCOPE`) for folders on a Windows drive in WSL.
- `talia import` copies upstream's saved files and price list.

## Proof

`tests/oracle/regenerate.sh` records what upstream's real server answers for a
made-up home, price list and settings in ten windows and filters, and over four
restarts with deleted transcripts and a retention, with the files it saved;
`tests/it/main.rs` compares, with 1e-9 for sums whose order differs.
`tests/oracle/first-look.mjs` records the saved answers, a database that
changed and a slow Muse (`tests/it/first_look.rs`). It also
records Codex's speeds from turns written into upstream's database, and upstream's
names for folders of a made-up Windows drive.

## Missing

- Cursor's usage (an account call, not files) is neither read nor asked about.
- Upstream reuses a walk of one folder within `maxStaleMs` for another window;
  here only a whole answer is reused.
- Two requests that ask the same at once both read.
- A scan file of an older version is read as upstream reads it, except that the
  reader states in it are not checked: a damaged state does not drop its entry.
