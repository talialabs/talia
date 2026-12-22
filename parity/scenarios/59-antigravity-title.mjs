// The first title of a thread, written by Antigravity in a session of its own
// that may do nothing, in a folder that is removed again.
import { antigravity } from "./shared/antigravity.mjs";
import { createProject, turnEnds, watchThread } from "./shared/flows.mjs";

const TITLE = "A title by Antigravity";
const { model } = antigravity;

export default {
  ...antigravity,
  title: "a title written by antigravity",
  priority: 2,
  racing: {
    "thread.metadata-updated": "the title is written beside the first turn",
    "provider-session.updated": "written by the session's own writer beside the events of the run",
  },
  settings: { ...antigravity.settings, textGenerationModelSelection: model },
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
    // Subscribed once the title and the held reply are there: what a client is
    // told before that depends on how fast each was written.
    await t.settle(5000);
    const thread = await watchThread(t, threadId);
    await thread.waitFor((item) => JSON.stringify(item).includes(TITLE), "the title");
    await t.settle();
    t.releaseAgy("go");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await thread.close();
  },
};
