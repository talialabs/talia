// Signing in to an MCP server that the agent holds itself: the server only hands
// the address the person pasted to the agent that started the sign-in.
import { createProject, createThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const NAME = "needs-auth-agent";
const BACK = "http://127.0.0.1:1455/callback";

export default {
  title: "An MCP server the agent signs in to",
  priority: 3,
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const transport = { type: "http", url: "http://127.0.0.1:9/mcp", headers: [] };
    await t.call("add the server", "server.updateSettings", {
      patch: { mcpServers: { [NAME]: { enabled: true, transport } } },
    });
    const threadId = await createThread(t, projectId);
    const thread = await watchThread(t, threadId);
    const config = await t.subscribe("config stream", "subscribeServerConfig", {}, { recorded: false });
    const wantsSignIn = (item) =>
      item.payload?.providers
        ?.find(({ instanceId }) => instanceId === "claudeAgent")
        ?.mcpStartupFailures?.find(({ name }) => name === NAME);

    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    const failed = await config.waitFor((item) => wantsSignIn(item) !== undefined, "the server wants a sign-in");
    t.record("what did not start", wantsSignIn(failed));
    const input = { ...wantsSignIn(failed).signIn, server: NAME };

    const complete = (label, callbackUrl) =>
      t.call(label, "provider.mcpSignIn.complete", { ...input, callbackUrl });
    await complete("complete before a start", `${BACK}?code=walk&state=parity`);
    await t.call("start", "provider.mcpSignIn.start", input);
    await complete("not an address", "nothing of the sort");
    await complete("an address the agent refuses", `${BACK}?state=parity`);
    await complete("complete", `  ${BACK}?code=walk&state=parity  `);
    await config.waitFor(
      (item) => item.type === "providerStatuses" && wantsSignIn(item) === undefined,
      "the sign-in is no longer wanted",
    );
    await t.call("start when signed in", "provider.mcpSignIn.start", input);
    await complete("complete again", "nothing of the sort");
    await t.call("a thread that is not there", "provider.mcpSignIn.start", { ...input, providerThreadId: "parity-none" });
    await config.close();
    await thread.close();
  },
};
