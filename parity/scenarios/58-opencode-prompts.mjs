// What OpenCode is sent beside plain text: an image with a message, one of its
// slash commands, and the MCP servers of the settings.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

function entries(t) {
  const path = join(dirname(t.project), "opencode.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

/** The folder of the attachments and their random ids differ. */
const placed = (value) =>
  JSON.parse(
    JSON.stringify(value)
      .replace(/(file:\/\/)?[^"\s\\]*\/attachments\//g, "ATTACHMENTS/")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "ID"),
  );

/** The prompts and commands, without the instructions beside them. */
const sent = (t) =>
  entries(t)
    .filter((entry) => entry.method === "POST" && /\/(prompt_async|command)$/.test(entry.path ?? ""))
    .map(({ path, body: { system: _system, messageID: _id, ...body } }) =>
      placed({ to: path.split("/").at(-1), ...body }),
    );

/** The servers of the settings as OpenCode was told of them, each once. */
function servers(t) {
  const added = entries(t)
    .filter((entry) => entry.method === "POST" && entry.path === "/mcp")
    .map((entry) => entry.body)
    // The server's own tools come with an address and a token of the session.
    .map((body) => (body.config?.headers?.Authorization?.startsWith("Bearer ") && body.config.url.includes("127.0.0.1") ? { name: "the server's own tools" } : body));
  const once = new Map(added.map((body) => [body.name, body]));
  return [...once.values()].sort((a, b) => a.name.localeCompare(b.name));
}

const variable = (name, value) => ({ name, value });

export default {
  title: "attachments, commands and MCP servers of opencode",
  priority: 2,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    await t.call("add the servers", "server.updateSettings", {
      patch: {
        mcpServers: {
          local: { enabled: true, transport: { type: "stdio", command: "true", args: ["--flag"], env: [variable("PLAIN", "one")] } },
          remote: { enabled: true, transport: { type: "http", url: "http://mcp.invalid/x", headers: [variable("X-Key", "two")] } },
          off: { enabled: false, transport: { type: "stdio", command: "true", args: [], env: [] } },
        },
      },
    });
    const { threadId, thread } = await openThread(t);
    const kept = await t.call("keep the image", "assets.persistChatAttachments", {
      threadId,
      messageId: t.id("message-look"),
      attachments: [{ type: "image", name: "dot.png", mimeType: "image/png", sizeBytes: Buffer.from(PNG, "base64").length, dataUrl: `data:image/png;base64,${PNG}` }],
    });
    const { attachments } = kept.exit.value;
    await sendMessage(t, threadId, "look", "PARITY look at it", { attachments });
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await sendMessage(t, threadId, "init", "/init PARITY the tests");
    await turnEnds(thread, "completed", 2);
    await t.settle();
    t.record("what opencode was sent", sent(t));
    t.record("the servers opencode was told of", servers(t));
    await thread.close();
  },
};
