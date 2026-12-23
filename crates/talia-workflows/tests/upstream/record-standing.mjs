// Records what upstream's `standingOf` and `isSettled` (`WorkflowForge.ts`) say
// of pull requests, for `src/forge.rs`. After `. scripts/upstream-env.sh`:
//   node crates/talia-workflows/tests/upstream/record-standing.mjs
import { writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const { standingOf, isSettled } = await import(
  pathToFileURL(`${upstream}/apps/server/src/workflows/WorkflowForge.ts`).href
);

const check = (status, extra = {}) => ({ name: status, status, ...extra });
const lists = [
  [],
  [check("success")],
  [check("success"), check("pending")],
  [check("failure"), check("pending")],
  [check("failure"), check("success")],
  [check("cancelled")],
  [check("action-required")],
  [check("neutral"), check("skipped")],
  [check("pending", { placeholder: true })],
  [check("failure"), check("success", { required: true })],
  [check("pending", { required: false }), check("failure", { required: true })],
  [check("pending", { required: true, placeholder: true }), check("success")],
];
const cases = [];
for (const state of ["open", "closed", "merged"]) {
  for (const checks of lists) {
    const detail = { state, checks, mergeability: "unknown", url: "https://example.test/pull/1" };
    const standing = standingOf(detail);
    const settled = [];
    for (const until of ["checks", "merged", "closed"]) {
      for (const without of [0, 119_999, 120_000]) {
        settled.push({ until, without, is: isSettled(until, standing, without) });
      }
    }
    cases.push({ detail, standing, settled });
  }
}
writeFileSync(
  new URL("../fixtures/standing.json", import.meta.url),
  `${JSON.stringify(cases, null, 1)}\n`,
);
console.log(cases.length, "cases");
