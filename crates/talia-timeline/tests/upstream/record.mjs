// What upstream's redesign tells a client about a tool call whose output and
// diff it does not send (`projectTurnItemForWire`): the failed tests and the
// changed lines, and what the pinned app's server, which counts neither, sends
// of the same items (`pinned`). Writes expected.json beside it. The cases are
// invented.
//
//   TALIA_REDESIGN=<merged tree with node_modules> TALIA_UPSTREAM=<the pin> node record.mjs
// (docs/upstream/redesign-delta.md; run with upstream's Node).

import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const tree = process.env.TALIA_REDESIGN ?? NodePath.join(NodeOS.homedir(), "code/t3code-base");
const { projectTurnItemForWire } = await import(
  pathToFileURL(NodePath.join(tree, "packages/shared/src/wireProjection.ts")).href
);
const { projectTurnItemForWire: pinned } = await import(
  pathToFileURL(NodePath.join(process.env.TALIA_UPSTREAM, "apps/server/src/orchestration-v2/WireProjection.ts")).href
);
// The fields every item has, which a case leaves out; `tests/it` adds the same.
const BASE = {
  id: "item", threadId: "thread", runId: null, nodeId: null,
  providerThreadId: null, providerTurnId: null, nativeItemRef: null,
  parentItemId: null, ordinal: 1, title: null, startedAt: null,
  completedAt: null, updatedAt: "2026-01-01T00:00:00.000Z",
};
const here = NodePath.dirname(fileURLToPath(import.meta.url));

const command = (input, output, over = {}) => ({ type: "command_execution", status: "completed", input, output, ...over });
const failed = (input, output) => command(input, output, { exitCode: 1 });
const file = (over) => ({ type: "file_change", status: "completed", fileName: "a.rs", ...over });
const one = (operation) => [{ operation, path: "a.rs" }];

const RUNNERS = [
  "vitest run", "npx jest", "pytest -q", "cargo test", "go test ./...", "pnpm test", "pnpm run test:unit", "npm t",
  "bun test", "yarn run t", "cd web && playwright test", "./node_modules/.bin/vitest", "CI=1 ctest", "dotnet test;true",
  "PYTEST", "cargo nextest run", "cargo build", "echo vitestx", "npm testing", "make test", "git log --grep test",
];
const OUTPUTS = [
  " Tests  3 failed | 2 passed (5)", "Tests:       1 failed, 2 total", "\r Test 4 failed", " 2 fail\n 8 pass",
  "test result: FAILED. 5 passed; 2 failed; 0 ignored", "==== 3 failed, 1 passed in 0.1s ====", "=== 0 failed ===",
  "--- FAIL: TestA (0.00s)\n    --- FAIL: TestA/b\nFAIL", "Tests  0 failed", "nothing to count", "Tests 99999999999999999999 failed",
  "progress\rTests 7 failed", "a 3 fail", "=== 2 failed ===\r\n", "test result: ok. 3 passed", "Tests: 1 failedx",
];

const DIFF = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,3 @@\n x\n-y\n+z\n+w\n--- was a comment\n";
const EDIT = JSON.stringify({
  filePath: "a.rs",
  originalFile: "old [ { \" + - \n",
  structuredPatch: [
    { oldStart: 1, lines: [" a", "-b \"quoted\" ]", "+c \\", "+d"] },
    { oldStart: 9, lines: ["-e"] },
  ],
  userModified: false,
});

const cases = [
  ...RUNNERS.map((input) => failed(input, "Tests  3 failed")),
  ...OUTPUTS.map((output) => failed("vitest", output)),
  command("vitest", "Tests 2 failed"),
  command("vitest", "Tests 2 failed", { exitCode: 0 }),
  command("vitest", "Tests 2 failed", { outputIndicatesFailure: true }),
  command("vitest", "error: command not found\nTests 2 failed"),
  failed("vitest", `Tests 5 failed\n${"x".repeat(40000)}`),
  failed("vitest", `${"é".repeat(40000)}\nTests 6 failed`),
  command("vitest", undefined, { exitCode: 1 }),

  file({ diffStr: "one\n\ntwo\n", changes: one("add") }),
  file({ diffStr: "one\ntwo", changes: one("delete") }),
  file({ diffStr: "", changes: one("add") }),
  file({ diffStr: DIFF, changes: one("add") }),
  file({ diffStr: "one\n", changes: one("update") }),
  file({ diffStr: "one\n", changes: [...one("add"), ...one("add")] }),
  file({ diffStr: DIFF }),
  file({ diffStr: `${DIFF}diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -0,0 +1 @@\n+n` }),
  file({ diffStr: "--- a\n+++ b\n+no hunk" }),
  file({ diffStr: EDIT }),
  file({ diffStr: `  ${EDIT}\n` }),
  file({ diffStr: JSON.stringify({ type: "create", filePath: "a", content: "a\nb\n", structuredPatch: [] }) }),
  file({ diffStr: JSON.stringify({ type: "create", filePath: "a", content: "" }) }),
  file({ diffStr: JSON.stringify({ type: "create", filePath: "a" }) }),
  file({ diffStr: '{"type":"create", broken' }),
  file({ diffStr: '{"type":"update","content":"a"}' }),
  file({ diffStr: '{"structuredPatch":[]}' }),
  file({ diffStr: "  ", oldStr: "a\nb\nc", newStr: "a\nB\nB2\nc" }),
  file({ oldStr: "a\na\na", newStr: "a\na" }),
  file({ newStr: "x\ny" }),
  file({ oldStr: "x\n" }),
  file({ oldStr: "same", newStr: "same" }),
  file({}),
  file({ diffStr: DIFF, additions: 9 }),
  file({ diffStr: DIFF, status: "failed" }),
  file({ diffStr: "  ", status: "failed", oldStr: "a", newStr: "b" }),
];

const answers = cases.map((item) => {
  const sent = projectTurnItemForWire(item);
  const told = {};
  for (const key of ["outputIndicatesFailure", "failedTestCount", "additions", "deletions"]) {
    if (sent[key] !== undefined) told[key] = sent[key];
  }
  return { item, told, pinned: pinned({ ...BASE, ...item }) };
});
NodeFS.writeFileSync(NodePath.join(here, "expected.json"), `${JSON.stringify(answers, null, 1)}\n`);
