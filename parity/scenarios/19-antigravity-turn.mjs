// Turns against Antigravity: text, a command, a file and a checklist.
import { antigravity } from "./shared/antigravity.mjs";
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  ...antigravity,
  title: "turns against antigravity",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "hello", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await sendMessage(t, threadId, "tool", "PARITY TOOL please");
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await sendMessage(t, threadId, "write", "PARITY WRITE a file");
    await turnEnds(thread, "completed", 3);
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();
    await sendMessage(t, threadId, "plan", "PARITY PLAN the work", {
      modelSelection: {
        instanceId: "antigravity",
        model: "gemini-parity-flash",
        options: [{ id: "thinking", value: "low" }],
      },
    });
    await turnEnds(thread, "completed", 4);
    await t.settle();
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
