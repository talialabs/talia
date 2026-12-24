// Writes expected/details_totals.json: the counts of the redesigned details card's Changes row, as
// `formatDiffTotal` of its `GitActionsControl.tsx` writes them. The function is inside a component,
// so it is repeated here, after a look that the component still has it. Needs a checkout of the
// card's code at $REFURNISH and Node (`. scripts/upstream-env.sh`), then `node details_totals.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const CARD = "121103fdb09f1065995f0f7fc9e53e7369c20656";
const repository = process.env.REFURNISH ?? join(homedir(), "code/refurnish");
const component = execFileSync(
  "git",
  ["-C", repository, "show", `${CARD}:apps/web/src/components/GitActionsControl.tsx`],
  { encoding: "utf8", maxBuffer: 1 << 24 },
);
if (!component.includes("count >= 100_000 ? formatCompactDiffCount(count) : formatDiffCount(count)")) {
  throw new Error("the card writes its totals another way now");
}

const full = new Intl.NumberFormat("en-US").format;
const compact = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 }).format;
const counts = [
  0, 1, 999, 1_000, 12_345, 99_999, 100_000, 100_049, 100_050, 123_456, 999_949, 999_950, 999_999,
  1_000_000, 1_249_999, 1_250_000, 2_300_000, 12_345_678, 999_949_999, 999_950_000, 1_500_000_000,
  999_950_000_000, 1_234_567_890_123,
];
mkdirSync("expected", { recursive: true });
writeFileSync(
  "expected/details_totals.json",
  `${JSON.stringify(counts.map((count) => [count, count >= 100_000 ? compact(count) : full(count)]))}\n`,
);
