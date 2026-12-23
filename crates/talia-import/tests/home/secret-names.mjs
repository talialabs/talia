// Writes the names upstream's server gives the files with the keys of issue
// trackers, as `tests/fixtures/issue-tracker-secrets.json`.
//
//   . scripts/upstream-env.sh && node crates/talia-import/tests/home/secret-names.mjs
import { writeFileSync } from "node:fs";

import { UPSTREAM } from "../../../../parity/lib/upstream.mjs";

const { issueTrackerSecretName } = await import(
  `${UPSTREAM}/apps/server/src/issue/IssueTrackerHostLive.ts`
);

const accounts = [
  ["linear", null],
  ["linear", "later"],
  ["linear", "earlier"],
  ["jira", null],
  ["jira", "work"],
];
const names = accounts.map(([tracker, account]) => ({
  tracker,
  account,
  file: `${issueTrackerSecretName(tracker, account)}.bin`,
}));
writeFileSync(
  new URL("../fixtures/issue-tracker-secrets.json", import.meta.url),
  `${JSON.stringify(names, null, 2)}\n`,
);
