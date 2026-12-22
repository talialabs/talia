// What an MCP server asks through Codex: a card with its choices, one for a
// tool of the server's own MCP server whose lasting yes the project keeps, and
// questions in a message that Codex does not wait for.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const card = (type) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting";

export default {
  title: "questions of mcp servers and of messages",
  priority: 2,
  codex: true,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    const asked = async (type) => {
      const fresh = (item) => card(type)(item) && !seen.has(item.event.payload.requestId);
      const { requestId } = (await thread.waitFor(fresh, `a ${type}`)).event.payload;
      seen.add(requestId);
      await t.settle();
      return requestId;
    };
    const answer = (name, requestId, response) =>
      t.dispatch(name, { type: "runtime-request.respond", commandId: t.id(name), threadId, requestId, ...response });

    let run = 0;
    for (const [name, decision] of [
      ["once", "accept"],
      ["for the session", "acceptForSession"],
      ["no", "decline"],
    ]) {
      await sendMessage(t, threadId, `form ${name}`, "PARITY FORM please");
      await answer(`answer ${name}`, await asked("approval_request"), { decision });
      await turnEnds(thread, "completed", ++run);
      await t.settle();
    }

    await sendMessage(t, threadId, "tool", "PARITY TOOL please");
    await answer("allow the tool", await asked("approval_request"), { decision: "acceptAlways" });
    await turnEnds(thread, "completed", ++run);
    await t.settle();
    // It is not asked for again.
    await sendMessage(t, threadId, "tool again", "PARITY TOOL please");
    await turnEnds(thread, "completed", ++run);
    await t.settle();

    await sendMessage(t, threadId, "later", "PARITY LATER please");
    const question = await asked("user_input_request");
    await turnEnds(thread, "completed", ++run);
    await t.settle();
    await answer("answer later", question, { answers: { 0: "Blue", 1: "No" } });
    await turnEnds(thread, "completed", ++run);
    await t.settle();
    await thread.close();
  },
};
