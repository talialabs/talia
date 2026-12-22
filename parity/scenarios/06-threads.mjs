// Creating a thread and the changes the composer and sidebar make to it
// before any turn.
import { openThread, SHELL, synchronized } from "./shared/flows.mjs";

export default {
  title: "thread create and its settings",
  priority: 1,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const changes = [
      ["rename", { type: "thread.metadata.update", title: "Renamed thread" }],
      ["model", { type: "thread.model-selection.set", modelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" } }],
      ["runtime mode", { type: "thread.runtime-mode.set", runtimeMode: "approval-required" }],
      ["interaction mode", { type: "thread.interaction-mode.set", interactionMode: "plan" }],
    ];
    for (const [name, change] of changes) {
      await t.dispatch(name, { ...change, commandId: t.id(name.replace(" ", "-")), threadId });
    }
    await t.dispatch("a thread that is not there", {
      type: "thread.metadata.update",
      commandId: t.id("no-thread"),
      threadId: "parity-none",
      title: "None",
    });
    await thread.close();
    const shell = await t.subscribe("shell", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    await shell.close();
  },
};
