# Verifier: recordings of upstream

What exists, the format and the exact status are in [verifier/README.md](../../../verifier/README.md). In short, on 2026-12-21:

- **Recorded:** all 159 conversations on the new pin (Claude: 39), tape and final state from the same run.
- **Verified:** one playback inside upstream on an idle machine, 159 of 159 the same, event logs included.
- **Left:** playback 5 times out of 5, idle and with the CPU busy; playing the committed files through the new `run.sh`, which has not run yet; a second set with random order, for more merged batches; no Rust reads the tapes yet.
- **Breaks:** `talia-contracts`' test `answer_key` reads `verifier/expected` and compares its counts with `tests/fixtures/answer-key.json`, which was made from the old files. Regenerate that file with `tools/contracts-export/expect.mjs` (command in the test's header) when this is merged.

What surprised us:

- Recording the order that happened is not enough, because what the core reads between two commits also races. Letting the core come to rest before every step removes that whole class.
- The harness races too: it can see a pending request before the question that belongs to it is stored.
- Upstream's assertions reject some orders the scheduler can make, mostly those where git is faster than the provider.
- After a restart two consumers write the same record for the same event; only the condition of the write tells them apart.
- `ThreadViewers.whenViewed` waits in a way that looks like outside I/O, so upstream needs a one-line patch for rest to be detected.
