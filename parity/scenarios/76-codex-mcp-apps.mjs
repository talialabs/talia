// A tool of an MCP server that answers with an app, in a thread of Codex: its
// row, what the app may ask, and the captures that outlast or lose their turn.
import { eventOf, openThread, sendMessage, turnEnds, turnIsKept } from "./shared/flows.mjs";

const isItem = eventOf("turn-item.updated");
/** A tool row of the app's server that has ended, with or without its app. */
const ended = (item) =>
  isItem(item) && item.event.payload.type === "dynamic_tool" && item.event.payload.status !== "running";

export default {
  title: "an MCP app in a thread of codex",
  priority: 2,
  codex: true,
  covers: [
    "rpc:mcpApps.toolInfo",
    "rpc:mcpApps.callTool",
    "rpc:mcpApps.readResource",
    "rpc:mcpApps.updateModelContext",
  ],
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const rows = async (count, what) => {
      const found = () => {
        const byId = new Map(thread.items.filter(ended).map((item) => [item.event.payload.id, item.event.payload]));
        return [...byId.values()];
      };
      await thread.waitFor(() => found().length >= count, what);
      await t.settle();
      return found();
    };

    await sendMessage(t, threadId, "app", "PARITY APP");
    await turnIsKept(thread, "completed", 1);
    const [card] = await rows(1, "the card");
    const target = { threadId, itemId: card.id };

    for (const name of ["show", "refresh", "write", "model_only", "missing"]) {
      await t.call(`what is ${name}`, "mcpApps.toolInfo", { ...target, name });
    }
    for (const name of ["refresh", "model_only", "missing"]) {
      await t.call(`call ${name}`, "mcpApps.callTool", { ...target, name, arguments: { asked: name } });
    }
    await t.call("read the card", "mcpApps.readResource", { ...target, uri: "ui://walk/card" });
    await t.call("read what is gone", "mcpApps.readResource", { ...target, uri: "ui://walk/gone" });
    await t.call("leave a note", "mcpApps.updateModelContext", {
      ...target,
      conversationThreadId: threadId,
      content: [{ type: "text", text: "The card was looked at." }],
    });

    await sendMessage(t, threadId, "several", "PARITY APPS of three kinds");
    await turnIsKept(thread, "completed", 2);
    await rows(4, "three more rows");

    // Read only after its turn has ended.
    await sendMessage(t, threadId, "late", "PARITY APP LATE");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    t.releaseCodex();
    await rows(5, "the late card");
    await turnIsKept(thread, "completed", 3);

    // A Stop drops what is still being read.
    await sendMessage(t, threadId, "held", "PARITY APP HOLD");
    await thread.waitFor((item) => JSON.stringify(item).includes("The card is on its way."), "the comment");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 4,
      "the fourth run",
    );
    await t.settle();
    const runId = created.event.payload.id;
    await t.dispatch("interrupt", { type: "run.interrupt", commandId: t.id("interrupt"), threadId, runId });
    await turnEnds(thread, "interrupted", 4);
    await rows(6, "the plain row");
    await t.settle();
    await thread.close();

    // A request of an app never starts a session.
    await t.restart();
    await t.connect("again");
    await t.call("call after a restart", "mcpApps.callTool", { ...target, name: "refresh", arguments: {} });
    await t.call("read after a restart", "mcpApps.readResource", { ...target, uri: "ui://walk/card" });
  },
};
