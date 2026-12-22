// What the welcome page brings in: sessions that Claude Code and Codex left of
// work in this project, read from their own folders, made into threads that
// can be taken up.
import { appendFileSync, mkdirSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { createProject, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const CLAUDE = "11111111-2222-4333-8444-555555555555";
const LONG = "22222222-3333-4444-8555-666666666666";
const CODEX = "66666666-7777-4888-9999-000000000000";

export default {
  title: "importing agent sessions",
  priority: 1,
  async run(t) {
    // Yesterday, so that both sides read the same dates, within the 30 days.
    const when = new Date();
    when.setUTCHours(0, 0, 0, 0);
    when.setUTCDate(when.getUTCDate() - 1);
    const at = (second) => new Date(when.getTime() + second * 1000).toISOString();
    const lines = (records) => records.map((record) => `${JSON.stringify(record)}\n`).join("");
    const plant = (path, records, modified = when) => {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, lines(records));
      utimesSync(path, modified, modified);
      return path;
    };
    const folder = join(t.home, ".claude", "projects", t.project.replaceAll(/[^A-Za-z0-9]/g, "-"));
    const said = (sessionId, type, second, content) => ({
      type,
      sessionId,
      cwd: t.project,
      timestamp: at(second),
      message:
        type === "user" ? { role: "user", content } : { role: "assistant", model: "claude-haiku-4-5", content: [{ type: "text", text: content }] },
    });

    await t.connect();
    const projectId = await createProject(t);
    const bring = (label, payload = { projectId }) => t.call(label, "agentSessions.import", payload);
    await bring("with nothing to bring");

    const claude = plant(join(folder, `${CLAUDE}.jsonl`), [
      said(CLAUDE, "user", 1, "The password is heron.\nKeep it."),
      said(CLAUDE, "assistant", 2, "Kept."),
    ]);
    plant(
      join(folder, `${LONG}.jsonl`),
      Array.from({ length: 205 }, (_, index) => said(LONG, index % 2 === 0 ? "user" : "assistant", index, `message ${index}`)),
      new Date(when.getTime() - 60_000),
    );
    plant(
      join(t.home, ".codex", "sessions", at(0).slice(0, 4), at(0).slice(5, 7), at(0).slice(8, 10), `rollout-${at(0).slice(0, 19).replaceAll(":", "-")}-${CODEX}.jsonl`),
      [
        { type: "session_meta", timestamp: at(0), payload: { id: CODEX, cwd: t.project } },
        { type: "turn_context", timestamp: at(1), payload: { model: "gpt-5.5" } },
        { type: "event_msg", timestamp: at(2), payload: { type: "user_message", message: "Add a test" } },
        { type: "response_item", timestamp: at(3), payload: { type: "message", role: "assistant", content: [{ type: "output_text", text: "Added." }] } },
      ],
      new Date(when.getTime() - 120_000),
    );

    await t.call("scan", "agentSessions.scan", {});
    await bring("a project that is not there", { projectId: t.id("nowhere") });
    await bring("a folder that changed", { projectId, expectedWorkspaceRoot: join(t.home, "elsewhere") });
    await bring("the first time", { projectId, expectedWorkspaceRoot: t.project });
    await bring("again");
    const look = async (label, id) => {
      const thread = await watchThread(t, id, label);
      await thread.close();
    };
    const claudeThread = `import:claudeAgent:${CLAUDE}`;
    const codexThread = `import:codex:${CODEX}`;
    await look("the claude thread", claudeThread);
    await look("the long thread", `import:claudeAgent:${LONG}`);
    await look("the codex thread", codexThread);

    // The session goes on in the other program; its thread follows.
    const later = new Date(when.getTime() + 60_000);
    appendFileSync(claude, lines([said(CLAUDE, "user", 3, "And fig."), said(CLAUDE, "assistant", 4, "Kept too.")]));
    utimesSync(claude, later, later);
    await bring("after more was said");
    await look("the claude thread with more", claudeThread);

    // Taken up here, it is this server's from now on.
    const thread = await watchThread(t, claudeThread, "taken up");
    await sendMessage(t, claudeThread, "recall", "PARITY RECALL");
    await turnEnds(thread, "completed", 1);
    // Its checkpoint is taken after the run is over.
    const captured = (item) => item.event?.type === "turn-item.updated" && item.event.payload.type === "checkpoint";
    await thread.waitFor(captured, "the checkpoint");
    await t.settle();
    await thread.close();
    appendFileSync(claude, lines([said(CLAUDE, "user", 5, "Said outside afterwards.")]));
    utimesSync(claude, later, later);
    await bring("after it was taken up");

    // A deleted one is made anew.
    await t.dispatch("delete the codex thread", { type: "thread.delete", commandId: t.id("delete"), threadId: codexThread });
    await t.settle();
    await bring("after a delete");
    await t.settle();
    await look("the codex thread anew", codexThread);
  },
};
