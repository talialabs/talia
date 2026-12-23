// Writes expected/workflow_about.json: what the web app asks about an issue and a pull request,
// and the order it lists the answer's runs in, for `src/workflows/about.rs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const needed = "allWorkflowRunNodes(groupWorkflowRuns([], about.runs, about.questions))";
if (!source("packages/client-runtime/src/state/server.ts").includes(needed)) {
  throw new Error(`the server state no longer has ${needed}`);
}

const PROGRAM = `
export {
  allWorkflowRunNodes,
  groupWorkflowRuns,
  workflowRunsAboutIssue,
  workflowRunsAboutPullRequest,
} from "./src/workflows.ts";
`;

const at = (time) => `2026-12-21T${time}.000Z`;
const run = (runId, workflow, started, ended, more = {}) => ({
  runId, workflow, version: 1, title: runId, status: ended === null ? "running" : "completed",
  detail: null, result: null, pauses: 0, retired: false, resumesAt: null, parentRunId: null,
  parentStep: null, startedAt: at(started), updatedAt: at(started),
  endedAt: ended === null ? null : at(ended), ...more,
});
// Newest first, as the server answers.
const about = {
  runs: [
    run("zeta-over", "zeta", "11:00:00", "11:10:00"),
    run("Beta-over", "Beta", "10:50:00", "10:55:00"),
    run("alpha-child-late", "alpha", "10:45:00", null, { parentRunId: "ship-running" }),
    run("alpha-child-early", "alpha", "10:40:00", "10:41:00", { parentRunId: "ship-running" }),
    run("asked", "release", "10:30:00", null),
    run("ship-running", "ship", "10:20:00", null),
    run("ship-over", "ship", "10:15:00", "10:16:00"),
    run("alpha-over", "alpha", "10:10:00", "10:11:00"),
    run("paused", "nightly", "10:05:00", null, { status: "paused" }),
    run("parent-of-asked", "docs", "10:00:00", "10:01:00"),
    run("child-asks", "docs", "09:59:00", null, { parentRunId: "parent-of-asked" }),
    run("orphan", "ship", "09:00:00", null, { parentRunId: "not-listed" }),
  ],
  questions: [
    { runId: "asked", name: "go", kind: null, request: {}, askedAt: at("10:31:00"), thread: null },
    { runId: "child-asks", name: "go", kind: null, request: {}, askedAt: at("10:00:30"), thread: null },
  ],
};

const issue = { projectId: "p1", tracker: "github", scope: "harbor/lamps", key: "12" };
const ISSUES = [
  { reference: { ...issue, host: "git.example.com" }, detail: { url: "https://git.example.com/i/12", host: "other.example.com" } },
  { reference: issue, detail: { url: "https://example.com/i/12", host: "example.com" } },
  { reference: { ...issue, host: "" }, detail: { url: "https://example.com/i/12", host: "" } },
];
const pull = { projectId: "p1", repository: "harbor/lamps", number: 41 };
const PULLS = [
  { reference: { ...pull, host: "git.example.com" }, url: "https://example.com/harbor/lamps/pull/41" },
  { reference: pull, url: "https://Example.com:8443/harbor/lamps/pull/41" },
  { reference: { ...pull, host: "" }, url: "not an address" },
];

await withPackages(async (dir) => {
  const folder = join(dir, "packages/client-runtime");
  writeFileSync(join(folder, "web_about.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(folder, "web_about.ts")).href);
  const order = web
    .allWorkflowRunNodes(web.groupWorkflowRuns([], about.runs, about.questions))
    .map((node) => node.run.runId);
  const expected = {
    issues: ISSUES.map((one) => ({ ...one, input: web.workflowRunsAboutIssue(one.reference, one.detail) })),
    pulls: PULLS.map((one) => ({ ...one, input: web.workflowRunsAboutPullRequest(one.reference, one.url) })),
    about,
    order,
  };
  writeFileSync(new URL("expected/workflow_about.json", import.meta.url), `${JSON.stringify(expected, null, 2)}\n`);
});
