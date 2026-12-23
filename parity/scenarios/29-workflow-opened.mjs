// `issues.opened`: the first look only notes the time, and an issue opened while
// the server is down starts one run when it is back, once. GitHub is the walk's:
// a signed-in `gh` whose socket answers the listing with invented issues.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";

import { row, searched } from "../../crates/talia-issues/tests/upstream/fixtures.mjs";
import { servePage } from "../../crates/talia-pull-requests/tests/upstream/page-github.mjs";
import { writeSignedInGh } from "../../crates/talia-pull-requests/tests/upstream/page-publish.mjs";
import { createProject } from "./shared/flows.mjs";

const triage = (project) => `const { workflow, issues } = T3;

export default workflow(
  "triage",
  { version: 1, payload: T3.Issue, triggers: [issues.opened({ project: ${JSON.stringify(project)} })], resumeAfter: [] },
  Effect.fn(function* (issue) {
    return { title: issue.title, url: issue.url };
  }),
);
`;

export default {
  title: "a workflow run started by a new issue",
  priority: 3,
  covers: [],
  async run(t) {
    const git = ["remote", "add", "origin", "https://github.com/Acme/App.git"];
    execFileSync("git", git, { cwd: t.project, env: { PATH: process.env.PATH, HOME: t.home } });
    // A socket's path has to be short.
    const sockets = mkdtempSync("/tmp/parity-gh-");
    const socket = join(sockets, "gh.sock");
    writeSignedInGh(join(t.home, "..", "bin"), socket);
    // Newest first, as GitHub sorts them by creation.
    const opened = [row(1, { status: null })];
    const github = await servePage(socket, (name) => {
      if (name === "IssueViewer") return { data: { rateLimit: { cost: 1 }, viewer: { login: "octo" } } };
      if (!name.startsWith("IssueSearch")) return undefined;
      return { data: { rateLimit: { cost: 1 }, ...searched(opened) } };
    });
    try {
      await t.connect();
      await createProject(t);

      const until = async (read, what) => {
        for (let turn = 0; turn < 240; turn++) {
          const found = read();
          if (found) return found;
          await t.settle(500);
        }
        throw new Error(`${what} never came`);
      };
      const runs = () => t.database("SELECT status FROM workflow_runs ORDER BY rowid");
      const completed = (count) =>
        until(
          () => runs().length === count && runs().every((run) => run.status === "completed"),
          `run ${count}`,
        );
      const open = (number) => {
        const at = new Date().toISOString();
        opened.unshift(row(number, { createdAt: at, updatedAt: at, status: null }));
      };

      await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
      await t.call("save", "workflows.saveDefinition", { name: "triage.ts", source: triage(t.project) });
      await until(() => t.database("SELECT 1 FROM workflow_triggers").length === 1, "the first look");

      // Each restart looks at once; what the look before it read starts nothing.
      for (const [count, number] of [[1, 2], [2, 3]]) {
        open(number);
        await t.restart();
        await t.connect();
        await completed(count);
      }
      await t.settle(1000);
      const ids = t.database("SELECT run_id FROM workflow_runs ORDER BY rowid").map((run) => run.run_id);
      for (const runId of ids) {
        await t.call("a run an issue started", "workflows.get", { runId });
      }
    } finally {
      github.close();
      rmSync(sockets, { recursive: true, force: true });
    }
  },
};
