// The first title of a thread, written by OpenCode in a session of its own that
// may only read and is removed again, and what OpenCode was asked for it.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createProject, turnEnds, watchThread } from "./shared/flows.mjs";

const TITLE = "A title by OpenCode";
const model = { instanceId: "opencode", model: "anthropic/claude-parity" };

/** What OpenCode was asked for the title: the turn takes other calls. */
function asked(t) {
  const path = join(dirname(t.project), "opencode.log");
  if (!existsSync(path)) return [];
  const entries = readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const forTitle = (entry) =>
    (entry.path === "/session" && String(entry.body?.title).startsWith("T3 Code ")) ||
    (entry.method === "POST" && /^\/session\/[^/]+\/message$/.test(entry.path ?? "")) ||
    entry.method === "DELETE";
  // Its session is numbered beside the turn's, in either order.
  return entries.filter(forTitle).map(({ pid: _pid, path: asked, ...entry }) => ({
    ...entry,
    path: asked.replace(/^\/session\/[^/]+/, "/session/it"),
  }));
}

export default {
  title: "a title written by opencode",
  priority: 2,
  racing: {
    "thread.metadata-updated": "the title is written beside the first turn",
    "provider-session.updated": "written by the session's own writer beside the events of the run",
  },
  agent: "opencode",
  model,
  settings: {
    textGenerationModelSelection: model,
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } },
  },
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const threadId = t.id("titled");
    // The turn is held until the title is there, so that their order is one.
    const text = "PARITY WAIT, say hello";
    await t.call("launch", "orchestration.launchThread", {
      commandId: t.id("launch-titled"),
      creationSource: "web",
      threadId,
      projectId,
      title: text,
      generateTitle: true,
      modelSelection: model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
      initialMessage: { messageId: t.id("message-titled"), text, attachments: [] },
    });
    // Watched once the title's session is gone: it is written right after.
    for (let left = 600; left > 0 && !asked(t).some((entry) => entry.method === "DELETE"); left--) {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    await t.settle();
    const thread = await watchThread(t, threadId);
    await thread.waitFor((item) => JSON.stringify(item).includes(TITLE), "the title");
    await t.settle();
    writeFileSync(join(dirname(t.project), "opencode.go"), "");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    t.record("how opencode is asked for a title", asked(t));
    await thread.close();
  },
};
