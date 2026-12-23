// The first title of a thread, written by a Muse of its own that may only read,
// and what Muse was asked for it. Then what a running Muse tells of the
// account's limits, in the list of providers, also after it was checked again.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createProject, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";
import { MUSE, written } from "./shared/muse.mjs";

const TITLE = "A title by Muse";

export default {
  title: "a title written by muse, and its limits",
  priority: 3,
  ...MUSE,
  settings: { ...MUSE.settings, textGenerationModelSelection: MUSE.model },
  racing: {
    ...MUSE.racing,
    "thread.metadata-updated": "the title is written beside the first turn",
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
      modelSelection: MUSE.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
      initialMessage: { messageId: t.id("message-titled"), text, attachments: [] },
    });
    // Watched once the title's Muse was asked: the run is still on its way before.
    for (let left = 600; left > 0 && !written(t).some((entry) => entry.method === "turn/start"); left--) {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    await t.settle(1500);
    const thread = await watchThread(t, threadId);
    await thread.waitFor((item) => JSON.stringify(item).includes(TITLE), "the title");
    await t.settle();
    writeFileSync(join(dirname(t.project), "muse.go"), "");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    t.record("how muse is asked for a title", written(t));

    await sendMessage(t, threadId, "usage", "PARITY USAGE");
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await thread.close();

    const look = async (label) => {
      const config = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
      const muse = current.providers.find((provider) => provider.instanceId === "muse");
      t.record(label, { auth: muse.auth, usageLimits: muse.usageLimits, commands: muse.slashCommands });
      await config.close();
    };
    await look("the limits");
    await t.call("check again: asked", "server.refreshProviders", { instanceId: "muse", omitProviders: true });
    await t.settle(1500);
    await look("the limits after a check");
  },
};
