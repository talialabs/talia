// A conversation that was had in another program is brought in and taken up with
// Antigravity, which is told what was said.
import { mkdirSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { antigravity } from "./shared/antigravity.mjs";
import { createProject, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const CLAUDE = "11111111-2222-4333-8444-555555555555";

export default {
  ...antigravity,
  title: "an imported thread on antigravity",
  priority: 2,
  racing: { "context-handoff.updated": "written by the run's start, which notes that the agent has the history, while its turn is stored" },
  async run(t) {
    // Yesterday, so that both sides read the same dates, within the 30 days.
    const when = new Date();
    when.setUTCHours(0, 0, 0, 0);
    when.setUTCDate(when.getUTCDate() - 1);
    const at = (second) => new Date(when.getTime() + second * 1000).toISOString();
    const said = (type, second, text) => ({
      type,
      sessionId: CLAUDE,
      cwd: t.project,
      timestamp: at(second),
      message:
        type === "user"
          ? { role: "user", content: text }
          : { role: "assistant", model: "claude-haiku-4-5", content: [{ type: "text", text }] },
    });
    const folder = join(t.home, ".claude", "projects", t.project.replaceAll(/[^A-Za-z0-9]/g, "-"));
    const path = join(folder, `${CLAUDE}.jsonl`);
    mkdirSync(dirname(path), { recursive: true });
    const records = [said("user", 1, "The password is heron.\nKeep it."), said("assistant", 2, "Kept.")];
    writeFileSync(path, records.map((record) => `${JSON.stringify(record)}\n`).join(""));
    utimesSync(path, when, when);

    await t.connect();
    const projectId = await createProject(t);
    await t.call("import", "agentSessions.import", { projectId, expectedWorkspaceRoot: t.project });
    const threadId = `import:claudeAgent:${CLAUDE}`;
    const thread = await watchThread(t, threadId);
    await sendMessage(t, threadId, "recall", "PARITY RECALL", { modelSelection: t.model });
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await sendMessage(t, threadId, "more", "PARITY hello");
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
