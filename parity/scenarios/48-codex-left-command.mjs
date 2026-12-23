// A command Codex leaves running ends after its turn: the server tells the
// thread with a message of its own, and the agent goes on with it.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const why = "the end of the command is stored beside the events of the turn it asks for";
const asks =
  "when the turn ends the server asks both by itself: upstream sends the list first, talia starts them together, and nothing depends on it";

export default {
  title: "a codex command that ends after its turn",
  priority: 1,
  codex: true,
  racing: {
    "provider-session.updated": why,
    "provider-thread.updated": why,
  },
  racingRequests: { "thread/backgroundTerminals/list": asks, "thread/sample": asks },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "leave", "PARITY LEAVE a build");
    await turnEnds(thread, "completed", 1);
    await t.settle(2000);
    t.releaseCodex();
    await turnEnds(thread, "completed", 2);
    await t.settle(2000);
    await t.codexReceived(
      (entry) => entry.method === "turn/start" && JSON.stringify(entry).includes("Background command completed"),
      "the word of the command",
    );
    await thread.close();
  },
};
