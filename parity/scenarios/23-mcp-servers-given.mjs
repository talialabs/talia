// The MCP servers Claude, Codex and Antigravity are handed: the machine's and
// the project's, the switched off ones not, with secrets and `${…}` references
// filled in, and what a change of the settings does to a session that runs.
// The scripted agents log what they were given; no server is ever started.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { antigravity } from "./shared/antigravity.mjs";
import { createProject, createThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const variable = (name, value, sensitive = false) => ({ name, value, sensitive });
const stdio = (command, { args = [], env = [], enabled = true } = {}) => ({
  enabled,
  transport: { type: "stdio", command, args, env },
});
const http = (path, { headers = [], enabled = true } = {}) => ({
  enabled,
  transport: { type: "http", url: `http://127.0.0.1:9/${path}`, headers },
});

const skill = (folder, name, description) => {
  mkdirSync(join(folder, ".claude", "skills", name), { recursive: true });
  writeFileSync(
    join(folder, ".claude", "skills", name, "SKILL.md"),
    `---\nname: ${name}\ndescription: ${description}\n---\nDo it.\n`,
  );
};

export default {
  ...antigravity,
  title: "the MCP servers agents are given",
  priority: 1,
  codex: true,
  async run(t) {
    const home = join(dirname(t.project), "home");
    // A variable only the login shell has, and one that is empty there.
    writeFileSync(join(home, ".profile"), "export FROM_PROFILE=of-the-login-shell\nexport EMPTY_THERE=\nexport NOT_THE_DEFAULT=of-the-profile\n");
    // Skills of the machine and of the project, one of them by a name the settings switch off.
    skill(home, "some-skill", "A skill the settings switch off");
    skill(home, "Other-Skill", "A skill of this machine");
    skill(t.project, "project-skill", "A skill of this project");
    // A server of Antigravity's own file, by a name the settings use too.
    mkdirSync(join(home, ".gemini", "config"), { recursive: true });
    writeFileSync(
      join(home, ".gemini", "config", "mcp_config.json"),
      JSON.stringify({ mcpServers: { "agy-own": { command: "true" } } }),
    );
    await t.connect();
    const projectId = await createProject(t);
    const mcpServers = {
      // Found on PATH: Antigravity is given the whole path.
      local: stdio("node", {
        args: ["--dir", "/data/${USER}", "${NOT_SET:-a default}", "${NOT_THE_DEFAULT:-a default}"],
        env: [variable("PLAIN", "${env:FROM_PROFILE}"), variable("TOKEN", "stored-token", true)],
      }),
      nowhere: stdio("no-such-program", { env: [variable("SAME", "first"), variable("SAME", "last")] }),
      remote: http("mcp/${USER}", {
        headers: [variable("Authorization", "Bearer ${FROM_PROFILE}"), variable("X-Key", "stored-key", true)],
      }),
      // Left out: neither the server nor the login shell has these.
      "not-set": http("not-set", { headers: [variable("X-Key", "${NOT_SET}")] }),
      "empty-there": http("empty-there", { headers: [variable("X-Key", "${EMPTY_THERE}")] }),
      "switched-off": http("switched-off", { enabled: false }),
      "off-here": http("off-here"),
      "agy-own": http("agy-own"),
      // Plain HTTP to another machine: never signed in to.
      elsewhere: { enabled: true, transport: { type: "http", url: "http://mcp.invalid/x", headers: [] } },
    };
    const inProject = {
      "of-project": stdio("of-project", { env: [variable("KEY", "project-key", true)] }),
      "off-here": { enabled: false },
      "switched-off": { enabled: true },
    };
    await t.call("add the servers", "server.updateSettings", {
      patch: {
        mcpServers,
        projectSettingsOverrides: { [projectId]: { mcpServers: inProject } },
        disabledSkills: ["some-skill"],
        disabledAgentMcpServers: ["their-own"],
      },
    });

    // What Settings → Tools lists: no secrets, and nothing listens on port 9.
    await t.call("list the servers", "mcpGateway.servers", {});
    await t.call("list the project's servers", "mcpGateway.servers", { projectId });
    // What a new thread gets, and a thread nobody has.
    await t.call("list the tools", "tools.list", {});
    await t.call("list the project's tools", "tools.list", { projectId });
    await t.call("list the tools of no thread", "tools.list", { threadId: t.id("no-thread"), projectId });

    const agents = [
      { name: "claude" },
      { name: "codex", model: { instanceId: "codex", model: "gpt-parity" } },
      { name: "antigravity", model: antigravity.model },
    ];
    for (const agent of agents) {
      const threadId = await createThread(t, projectId, { name: `thread-${agent.name}`, model: agent.model ?? { instanceId: "claudeAgent", model: "claude-sonnet-4-6" } });
      agent.threadId = threadId;
      agent.thread = await watchThread(t, threadId, `thread ${agent.name}`);
      await sendMessage(t, threadId, `first ${agent.name}`, "PARITY hello", {
        modelSelection: agent.model ?? { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
      });
      await turnEnds(agent.thread, "completed", 1);
      await t.settle();
    }

    // A session that runs keeps what it was given.
    await t.call("change the servers", "server.updateSettings", {
      patch: { mcpServers: { local: null, added: http("added") } },
    });
    for (const agent of agents) {
      await sendMessage(t, agent.threadId, `second ${agent.name}`, "PARITY hello again", {
        modelSelection: agent.model ?? { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
      });
      await turnEnds(agent.thread, "completed", 2);
      await t.settle();
    }
    // A thread's own switches: they end its session, and the next one has other servers.
    const [claude] = agents;
    const switches = {
      mcpServers: { remote: false, "switched-off": false, added: true, "no-such": true },
      skills: { "some-skill": true, "other-skill": false, "nobody-has": false },
    };
    const switchTools = (label, id) =>
      t.dispatch(label, {
        type: "thread.tool-overrides.set",
        commandId: t.id(id),
        threadId: claude.threadId,
        toolOverrides: switches,
      });
    await t.call("list a thread's tools", "tools.list", { threadId: claude.threadId });
    await switchTools("switch the thread's tools", "switch-tools");
    await t.settle();
    await switchTools("switch them to what they are", "switch-tools-again");
    await t.call("list the switched tools", "tools.list", { threadId: claude.threadId });
    await sendMessage(t, claude.threadId, "third claude", "PARITY hello once more", {
      modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
    });
    await turnEnds(claude.thread, "completed", 3);
    await t.settle();
    // A server that stops ends its sessions in no order of its own, so all but one
    // end before that, one after the other. Codex is the one left: upstream also
    // unsubscribes from an archived thread, which talia's Codex does not yet.
    for (const agent of agents.filter((agent) => agent.name !== "codex")) {
      await t.dispatch(`archive ${agent.name}`, {
        type: "thread.archive",
        commandId: t.id(`archive-${agent.name}`),
        threadId: agent.threadId,
      });
      await t.settle();
    }
    for (const agent of agents) await agent.thread.close();
  },
};
