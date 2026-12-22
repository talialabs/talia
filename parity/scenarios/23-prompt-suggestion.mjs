// The message Claude predicts the person sends next: offered to whoever has the
// thread open, the last one kept, none when the setting is off.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const offers = (text) => (item) => item?.text === text;

export default {
  title: "prompt suggestions",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const suggestion = await t.subscribe("suggestion", "orchestration.subscribePromptSuggestion", { threadId });
    await t.settle();
    await sendMessage(t, threadId, "first", "PARITY SUGGEST Run the tests");
    await turnEnds(thread, "completed", 1);
    await suggestion.waitFor(offers("Run the tests"), "a suggestion");
    await t.settle();
    const later = await t.subscribe("suggestion, later", "orchestration.subscribePromptSuggestion", { threadId });
    await later.waitFor(offers("Run the tests"), "the same");
    await later.close();

    await sendMessage(t, threadId, "second", "PARITY SUGGEST Now ship it");
    await turnEnds(thread, "completed", 2);
    await suggestion.waitFor(offers("Now ship it"), "the next one");

    // Switched off, Claude is not asked and the old one stays with its run.
    await t.call("switch suggestions off", "server.updateSettings", { patch: { promptSuggestionsEnabled: false } });
    await t.settle();
    await sendMessage(t, threadId, "third", "PARITY SUGGEST Not this");
    await turnEnds(thread, "completed", 3);
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();
    await suggestion.close();
    await thread.close();
  },
};
