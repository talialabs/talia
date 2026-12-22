// Antigravity goes on after it has answered a prompt: the turn stays open while
// a command or a subagent works, and what `agy` says with no turn to hold it
// gets one of its own.
import { antigravity } from "./shared/antigravity.mjs";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  ...antigravity,
  title: "antigravity at work after its answer",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const says = async (words) => {
      await thread.waitFor((item) => JSON.stringify(item).includes(words), words);
      await t.settle(2000);
    };
    await sendMessage(t, threadId, "command", "PARITY LATER please");
    await t.claudeReceived((entry) => entry.prompt?.includes("PARITY LATER"), "the prompt");
    // Longer than a turn with nothing to wait for takes to end.
    await t.settle(5000);
    t.releaseAgy("done");
    await turnEnds(thread, "completed", 1);
    await t.settle(1000);
    t.releaseAgy("wake");
    // The reply ends only once its turn shows it, so that the end is the turn's
    // on both servers.
    await says("I woke up by myself.");
    t.releaseAgy("woke");
    await turnEnds(thread, "completed", 2);
    await t.settle(1000);
    await sendMessage(t, threadId, "subagent", "PARITY LEAVE please");
    await t.claudeReceived((entry) => entry.prompt?.includes("PARITY LEAVE"), "the prompt");
    await t.settle(5000);
    t.releaseAgy("report");
    await says("The watcher reported.");
    t.releaseAgy("reported");
    await turnEnds(thread, "completed", 3);
    await t.settle(1000);
    await thread.close();
  },
};
