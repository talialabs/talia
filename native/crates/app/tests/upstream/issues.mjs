// What the invented GitHub of `tests/it/issues.rs` answers, by the name of the request: the answers
// of the server's own issue tests. `node issues.mjs > issues.json` makes the file again.
import { issues } from "../../../../../crates/talia-issues/tests/upstream/page-github.mjs";

const names = [
  "IssueSearchWithStatus",
  "IssueViewer",
  "IssueDetailWithStatus",
  "IssueNodeId",
  "IssueStatuses",
];
process.stdout.write(`${JSON.stringify(Object.fromEntries(names.map((name) => [name, issues(name)])), null, 1)}\n`);
