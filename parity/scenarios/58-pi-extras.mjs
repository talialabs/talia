// What a thread of Pi has beside its turns: a title Pi writes itself, this
// server's tools in the extension Pi is given, a command of an extension,
// which no model answers, and work Pi starts by itself, which gets a run of its
// own, while the call it ends belongs to the run that began it.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a title, tools, a command of pi and work it starts by itself",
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

    await sendMessage(t, threadId, "wake", "PARITY WAKE");
    await turnEnds(thread, "completed", 4);
    await t.settle();
    writeFileSync(join(dirname(t.project), "pi.wake"), "");
    await turnEnds(thread, "completed", 5);
    await t.settle();
    await thread.close();
  },
};
