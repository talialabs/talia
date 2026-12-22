// A day's use of a home (`daily.mjs`), by upstream's server as it is and by
// talia after an import. A person must see the same.
//
//   scripts/heavy crates/talia-import/upstream/prove-daily target/debug/talia [--turns 30] [--home <folder>]
import { onBoth } from "./both.mjs";
import { daily } from "./daily.mjs";

await onBoth({ scenario: daily, same: "a person sees the same" });
