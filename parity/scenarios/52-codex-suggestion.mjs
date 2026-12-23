// The message Codex predicts the person sends next: asked in a turn it forgets,
// only after a message of a person, and not while the setting is off.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const offers = (text) => (item) => item?.text === text;

export default {
  title: "prompt suggestions of codex",
  priority: 1,
  codex: true,
  async run(t) {
    const home = join(dirname(t.project), "home", ".codex");
    mkdirSync(home, { recursive: true });
    const predicts = (text) =>
      writeFileSync(
        join(home, "parity-answers.json"),
        JSON.stringify({ "thread/sample": { text, responseId: `response-${text}`, inputTokens: 100, cachedInputTokens: 40, outputTokens: 7 } }),
      );
    predicts(" Run the tests \n");
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const suggestion = await t.subscribe("suggestion", "orchestration.subscribePromptSuggestion", { threadId });
    await t.settle();
    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    await suggestion.waitFor(offers("Run the tests"), "a suggestion");
    await t.settle();

    predicts("-");
    await sendMessage(t, threadId, "second", "PARITY hello again");
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await t.call("switch suggestions off", "server.updateSettings", { patch: { promptSuggestionsEnabled: false } });
    await t.settle();
    predicts("Not this");
    await sendMessage(t, threadId, "third", "PARITY hello once more");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await suggestion.close();
    await thread.close();
  },
};
