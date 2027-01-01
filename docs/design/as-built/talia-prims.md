# talia-prims

The parts of Effect 4.2.0 and of JavaScript whose results show on the wire or
in stored data, and the injected sources of time and chance.

## What exists

- `Clock` (`SystemClock`, `ManualClock`), `timeout`. `ManualClock::advance`
  completes due sleeps in deadline order, as `TestClock.adjust` does, on a
  current-thread runtime.
- `DateTimeUtc`: parses what `DateTime.make` accepts (a port of V8's date
  parser; `date_parse_in` is `Date.parse`), formats as `toISOString`, and
  serializes as `Schema.DateTimeUtc` does. `Zone` and `Parts`: the zoned
  arithmetic of scheduled tasks and Codex's reset times. Upstream stores no
  zoned value.
- `Duration`: inputs, `toMillis`, `format`, `DurationFromMillis` as JSON.
- `Random` (`SystemRandom`, `SeededRandom`), `next_int_between`, `shuffle`;
  `UuidSource` (`Uuids`), `uuid::v4`.
- `ids`: every shape in `IdAllocator.ts`.
- `Schedule`: spaced, exponential, cap, floor, jitter, `times`, `upTo`; `retry`.
  For `Effect.repeat` write the loop over `Clock::sleep`.
- `js`: `trim*`, `utf16_len`, `slice`, case, `encodeURI(Component)`,
  `decodeURIComponent`. `collate`: `localeCompare` plain, `numeric`, and
  `sensitivity: "base"`.
- `descriptors`: how many files the process may open. `raise` lifts the soft
  limit, `give_back` returns the old one to a program that was just started
  (Linux; elsewhere it keeps the larger one).
- `marks`: the processes of a Linux machine that have a line in their environment,
  which is how what an agent started is found again. Each is given to the caller the moment it is
  found, with a handle (`pidfd`) that the signal goes through: whoever gets the number later does not get it.
  The line is read once more with the handle in hand. Where the system gives no handle (Linux before 5.3, some
  sandboxes) the signal goes to the number.
  During an `exec` the kernel shows an empty environment, and one that is read in pieces is cut off where the
  `exec` fell. So each is read at once, and the empty ones are looked at again, all
  together, until they have one, have ended, or stayed the same 20 times (about 20 ms). Empty is only one whose
  process has its code already (`startcode` in `stat`): while the kernel still writes the environment it looks empty
  too, and the process can wait for a turn in it for longer than that. That one is looked at until 2 s are over
  (`LIMIT`, for all of them together and from the first repeated look on, but at least 20 looks for each).
  When another thread than the first does the `exec`, opening it fails for a moment
  (`EACCES`, `ESRCH`), because the first one is a zombie by then. Of a process of this user the
  other threads are asked then (`task/<thread>/environ`), also where it can be opened and gives nothing, as
  some systems do when the first thread has ended. Then it is looked at again in the same way.
  A process that seems to be gone is looked for three times: the kernel can say so of one that lives
  while a thread takes the number of the first one.
- `stack`: `runtime` builds every tokio runtime of the program with 8 MiB
  (`THREAD_STACK`) on the workers and the `spawn_blocking` threads; the store's
  threads have the same. A debug build aborted on a stack overflow with the
  2 MiB a thread has by itself.

## What is missing

- `String.prototype.normalize` and `Intl.Segmenter` (graphemes): use the
  `icu_normalizer` and `unicode-segmentation` crates where needed, and compare.
- `Intl.NumberFormat` and `Intl.DateTimeFormat` output.
- `DateTimeUtc`'s serde reads a string with no usable zone as a server in UTC
  would; `parse_in` takes the server's zone.
- `ids` replaces a lone surrogate in a part with U+FFFD, where upstream throws.

## What surprised us

- `Random.withSeed` is ISAAC, not PCG.
- `IdAllocator.ts` is in `packages/provider-core`.
- The pinned Rust knows a newer Unicode than Node 26 (17): `js` leaves the
  case of 41 newer letters alone. Re-check after either is upgraded.
- V8 rejects an unknown word that touches a number (`x5`) but not `x 5`.

## Proof

`tests/regenerate.sh` records Node's, Effect's and upstream's answers into
`tests/data/`.
