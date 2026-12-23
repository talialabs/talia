// The user's MCP servers and skills on OpenCode 2: registered for the thread on
// each turn and allowed by its rules, which an edit of the settings does not
// change while the session stays open; a skill a message names goes with its
// prompt, and with a steer.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

const variable = (name) => ({ name, value: `value-of-${name}` });
const docs = {
  enabled: true,
  transport: { type: "stdio", command: "docs-server", args: ["--quiet"], env: [variable("DOCS_KEY")] },
};
const wiki = {
  enabled: true,
  transport: { type: "http", url: "http://127.0.0.1:9/wiki", headers: [variable("X-Wiki")] },
};

export default {
  title: "user mcp servers and skills on opencode 2",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  // What talia does not offer yet of OpenCode 2; take each out as it is built.
  unbuilt: Object.fromEntries(
    ["canWaitForSubagents", "supportsBackgroundWait"].map((key) => [key, "not built"]),
  ),
  agent: "opencode2",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: {
    // talia offers no feedback tool, so upstream's agents are offered none here.
    agentFeedback: { mode: "off" },
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } },
  },
  async run(t) {
    await t.connect();
    // `docs` and `docs_wiki`: the longer pattern has to come last in the rules.
    await t.call("add the servers", "server.updateSettings", { patch: { mcpServers: { docs, docs_wiki: wiki } } });
    const { threadId, thread } = await openThread(t);
    let run = 0;
    const turn = async (name, words) => {
      await sendMessage(t, threadId, name, words);
      run += 1;
      await turnEnds(thread, "completed", run);
      await t.settle();
    };
    await turn("skill", "use $parity-review, not $nothing, and $parity-review again");
    await t.call("remove one", "server.updateSettings", { patch: { mcpServers: { docs_wiki: null } } });
    // The session opens again for the new mode, and reads the servers again.
    await t.dispatch("runtime mode", { type: "thread.runtime-mode.set", commandId: t.id("mode"), threadId, runtimeMode: "approval-required" });
    await t.settle();
    await turn("one", "and now");

    await sendMessage(t, threadId, "waiting", "PARITY WAIT for me");
    run += 1;
    await thread.waitFor(
      (item) => JSON.stringify(item).includes("Waiting for more.") && JSON.stringify(item).includes(`ordinal:${run}`),
      "the reply so far",
    );
    await t.settle();
    await sendMessage(t, threadId, "waiting-steer", "and use $parity-review");
    await turnEnds(thread, "completed", run);
    await t.settle();
    await thread.close();
    recordOpencode2(t);
  },
};
