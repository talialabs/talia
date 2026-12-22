// A day's use of a home (`daily.mjs`), by upstream's server as it is and by
// talia after an import. A person must see the same.
//
//   scripts/heavy crates/talia-import/upstream/prove-daily target/debug/talia [--turns 30] [--home <folder>]
import { onBoth } from "./both.mjs";
import { daily } from "./daily.mjs";

// Except that talia restores no files where T3 Code's threads can work too: it
// cannot see them. What the agent wrote stays, and so do the turns.
const refused = "File restore requires an isolated worktree.";
const instead = (step, theirs, ours) => {
  if (!["undo that, with files", "undo to before the import, with files"].includes(step)) return false;
  return (
    theirs?.ok === true &&
    ours?.refused?.startsWith(refused) &&
    ours.failure === null &&
    ours.left > theirs.left &&
    ours.file === "parity\n"
  );
};
await onBoth({ scenario: daily, instead, same: "a person sees the same, but for the undo with files" });
