// What a thread of Pi has beside its turns: a title Pi writes itself, this
// server's tools in the extension Pi is given, and a command of an extension,
// which no model answers.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a title, tools and a command of pi",
  priority: 3,
  agent: "pi",
  model: { instanceId: "pi", model: "anthropic/claude-parity" },
  settings: {
    providerInstances: { pi: { driver: "pi", enabled: true, config: {} } },
    textGenerationModelSelection: { instanceId: "pi", model: "anthropic/claude-parity" },
    promptSuggestionsEnabled: false,
  },
  racing: {
    "provider-session.updated": "written by the session as it opens while the run's start stores its own events",
    "thread.metadata-updated": "the title is written by a pi of its own while the run stores its events",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    // The thread is still unnamed: its title is only the seed.
    await sendMessage(t, threadId, "first", "PARITY hello", { titleSeed: "Parity thread" });
    await turnEnds(thread, "completed", 1);
    await thread.waitFor((item) => JSON.stringify(item).includes("A title from Pi"), "the title");
    await t.settle();

    await sendMessage(t, threadId, "tools", "PARITY TOOLS");
    await turnEnds(thread, "completed", 2);
    await t.settle();

    await sendMessage(t, threadId, "command", "/fix-tests");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
  },
};
