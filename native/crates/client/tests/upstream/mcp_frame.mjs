// Writes expected/mcp_frame.json: what the web app's own host says to an app of an MCP server and
// asks of the client, message by message, and what its code reads in a tool call's output. Needs
// `. scripts/upstream-env.sh`, then `node mcp_frame.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const files = ["packages/client-runtime/src/mcpApps/host.ts", "packages/shared/src/mcpApp.ts", "packages/shared/src/toolOutput.ts"];
// toolOutput.ts has other additions at that commit; what is read here is the same in both.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--", files[0], files[1]]);
const load = (path) => import(pathToFileURL(join(upstream, path)));
const host = await load(files[0]);
const shared = await load(files[1]);
const output = await load(files[2]);

const APP = {
  attachmentId: "thread-made-up-1", server: "harbour", tool: "tides", resourceUri: "ui://harbour/tides",
  csp: { connectDomains: ["https://tides.example"] },
};
const CONTEXT = {
  theme: "dark", styles: { variables: { "--color-text-primary": "#eee" } }, displayMode: "inline",
  availableDisplayModes: ["inline", "fullscreen"], containerDimensions: { width: 600, maxHeight: 2000 },
  platform: "desktop",
};
const request = (id, method, params) => ({ jsonrpc: "2.0", id, method, params });
const note = (method, params) => ({ jsonrpc: "2.0", method, params });
const initialize = (params = {}) => request(1, "ui/initialize", { protocolVersion: "2026-01-26", ...params });
const initialized = note("ui/notifications/initialized", {});
const RESULT = {
  content: [
    { type: "text", text: "high at noon" }, { type: "image", mimeType: "image/png" },
    { type: "video", data: "x" }, { type: "resource", resource: { uri: "ui://x", blob: "aGk=" } },
    { type: "resource_link", uri: "u", name: "n" }, 4, null,
  ],
  structuredContent: { noon: true }, isError: false, _meta: null,
};
const start = [{ receive: initialize() }, { receive: initialized }];

const scenarios = {
  opening: [
    { toolCall: { arguments: { port: "north" } } },
    { receive: initialize({ protocolVersion: "1900-01-01" }) },
    { toolCall: { arguments: { port: "north" }, result: RESULT } },
    { receive: initialized },
    { receive: initialized },
    { toolCall: { arguments: { port: "south" }, result: { content: [] } } },
    { receive: request(2, "ping") },
    { context: { ...CONTEXT, theme: "light", containerDimensions: { width: 400, maxHeight: 2000 } } },
    { context: { ...CONTEXT, theme: "light", containerDimensions: { width: 400, maxHeight: 2000 } } },
  ],
  result_after_input: [
    ...start,
    { toolCall: { arguments: "not an object" } },
    { toolCall: { arguments: { again: 1 } } },
    { toolCall: { arguments: { again: 2 }, result: { content: [{ type: "text", text: "a" }], isError: true } } },
    { toolCall: { arguments: {}, result: { content: [] } } },
  ],
  asking: [
    { context: { ...CONTEXT } },
    ...start,
    { receive: request(2, "tools/call", { name: "refresh", arguments: { a: 1 } }) },
    { answer: { ok: RESULT } },
    { receive: request("s", "tools/call", { name: "refresh" }) },
    { answer: { refuse: "Declined by the user." } },
    { receive: request(3, "tools/call", { name: "  " }) },
    { receive: request(4, "tools/call", { name: "x", arguments: [1] }) },
    { receive: request(5, "resources/read", { uri: "ui://harbour/map" }) },
    { answer: { ok: { contents: [{ uri: "ui://harbour/map", text: "t" }] } } },
    { receive: request(6, "resources/read", { uri: "" }) },
    { receive: request(7, "ui/open-link", { url: "HTTPS://tides.example/x" }) },
    { answer: { ok: {} } },
    { receive: request(8, "ui/open-link", { url: "file:///etc/passwd" }) },
    { receive: request(9, "ui/open-link", { url: "javascript:alert(1)" }) },
    { receive: request(10, "ui/message", { role: "user", content: [{ type: "text", text: " one " }, { type: "text", text: "two\n" }] }) },
    { answer: { fail: "" } },
    { receive: request(11, "ui/message", { role: "user", content: { type: "text", text: "single" } }) },
    { answer: { fail: "The thread is gone." } },
    { receive: request(12, "ui/message", { role: "assistant", content: [{ type: "text", text: "x" }] }) },
    { receive: request(13, "ui/message", { role: "user", content: [] }) },
    { receive: request(14, "ui/message", { role: "user", content: [{ type: "text", text: "  " }] }) },
    { receive: request(15, "ui/message", { role: "user", content: [{ type: "image", text: "x" }] }) },
    { receive: request(16, "ui/update-model-context", { content: [{ type: "text", text: "c" }] }) },
    { answer: { ok: {} } },
    { receive: request(17, "ui/update-model-context", { structuredContent: { k: 1 } }) },
    { answer: { ok: {} } },
    { receive: request(18, "ui/update-model-context", {}) },
    { answer: { ok: {} } },
    { receive: request(19, "ui/update-model-context", { content: "c" }) },
    { receive: request(20, "ui/update-model-context", { structuredContent: [1] }) },
    { receive: request(21, "sampling/createMessage", {}) },
    { receive: note("ui/notifications/size-changed", { width: 10, height: 432.6 }) },
    { receive: note("ui/notifications/size-changed", { width: 10 }) },
    { receive: note("ui/notifications/request-teardown", {}) },
    { receive: note("notifications/message", { level: "info" }) },
    { receive: { jsonrpc: "1.0", id: 30, method: "ping" } },
    { receive: { jsonrpc: "2.0", id: 31, result: {} } },
    { receive: "ping" },
  ],
  display_modes: [
    { receive: initialize({ appCapabilities: { availableDisplayModes: ["inline", "fullscreen", 3] } }) },
    { receive: initialized },
    { receive: request(2, "ui/request-display-mode", { mode: "pip" }) },
    { receive: request(3, "ui/request-display-mode", { mode: "inline" }) },
    { receive: request(4, "ui/request-display-mode", { mode: "fullscreen" }) },
    { answer: { ok: "fullscreen" } },
    { context: { ...CONTEXT, displayMode: "fullscreen", containerDimensions: { width: 900, height: 700 } } },
    { receive: request(5, "ui/request-display-mode", { mode: "inline" }) },
    { answer: { ok: "inline" } },
  ],
  undeclared_mode: [
    { receive: initialize({ appCapabilities: { availableDisplayModes: ["inline"] } }) },
    { receive: request(2, "ui/request-display-mode", { mode: "fullscreen" }) },
  ],
  downloads: [
    ...start,
    { receive: request(2, "ui/download-file", { contents: [
      { type: "resource", resource: { uri: "file:///a/b/report%20one.csv?x=1", mimeType: "text/csv", text: "a,b" } },
      { type: "resource", resource: { uri: "ui://x/", blob: "aGVsbG8=" } },
      { type: "resource", resource: { name: 'we/ir:d*na?me"<>|\u0001', text: "" } },
      { type: "resource_link", uri: "ui://harbour/" + "n".repeat(300), mimeType: "text/plain" },
      { type: "resource_link", uri: "ui://harbour/x", name: "  " },
    ] }) },
    { answer: { refuse: "Declined by the user." } },
    { receive: request(3, "ui/download-file", { contents: [{ type: "resource_link", uri: "u" }] }) },
    { answer: { fail: "gone" } },
    { receive: request(4, "ui/download-file", { contents: [{ type: "resource_link", uri: "u" }] }) },
    { answer: { ok: {} } },
    { receive: request(5, "ui/download-file", { contents: [] }) },
    { receive: request(6, "ui/download-file", { contents: [{ type: "text", text: "x" }] }) },
    { receive: request(7, "ui/download-file", { contents: [{ type: "resource", resource: { uri: "u" } }] }) },
    { receive: request(8, "ui/download-file", { contents: [{ type: "resource", resource: { blob: "!!" } }] }) },
  ],
  too_much: [
    ...start,
    ...Array.from({ length: 18 }, (_, index) => ({ receive: request(100 + index, "resources/read", { uri: "ui://r" }) })),
    { answer: { ok: { contents: [] } } },
    { receive: request(200, "resources/read", { uri: "ui://r" }) },
  ],
};

async function run(steps) {
  const said = [];
  const waiting = [];
  let context = CONTEXT;
  const ask = (kind, detail) => new Promise((resolve, reject) => {
    said.push({ ask: kind, ...detail });
    waiting.push({ resolve, reject });
  });
  const it = host.makeMcpAppHost({
    app: APP, hostVersion: "0.0.1",
    post: (message) => said.push({ post: JSON.parse(JSON.stringify(message)) }),
    hostContext: () => context,
    callTool: (input) => ask("callTool", input),
    readResource: (input) => ask("readResource", input),
    openLink: (url) => ask("openLink", { url }),
    sendMessage: (text) => ask("sendMessage", { text }),
    updateModelContext: (input) => ask("updateContext", input),
    requestDisplayMode: (mode) => ask("displayMode", { mode }),
    downloadFile: (list) => ask("download", { files: list.map((file) => file._tag === "embedded"
      ? { name: file.name, mime: file.mimeType, bytes: Buffer.from(file.bytes).toString("base64") }
      : { name: file.name, uri: file.uri, mime: file.mimeType ?? null }) }),
    onRequestTeardown: () => said.push({ close: true }),
    onSizeChanged: ({ height }) => height === undefined || said.push({ height }),
  });
  const out = [];
  for (const step of steps) {
    said.length = 0;
    if ("receive" in step) it.receive(step.receive);
    else if ("toolCall" in step) it.setToolCall(step.toolCall);
    else if ("context" in step) { context = step.context; it.updateHostContext(); }
    else {
      const { resolve, reject } = waiting.shift();
      if ("ok" in step.answer) resolve(step.answer.ok);
      else if ("refuse" in step.answer) reject(new host.McpAppHostRefusal({ message: step.answer.refuse }));
      else reject(new Error(step.answer.fail));
    }
    await new Promise((resolve) => setImmediate(resolve));
    out.push({ ...step, said: [...said] });
  }
  return out;
}

const conversations = {};
for (const [name, steps] of Object.entries(scenarios)) conversations[name] = await run(steps);

const good = { attachmentId: "a-1", server: "harbour", tool: "tides", resourceUri: "ui://harbour/tides" };
const outputs = [
  ["harbour.tides", { t3McpApp: good }], ["mcp__harbour__tides", { t3McpApp: good }],
  ["mcp__harbour__other", { t3McpApp: good }], ["tides", { t3McpApp: good }],
  ["harbour.tides", { t3McpApp: { ...good, resourceUri: "https://x" } }],
  ["harbour.tides", { t3McpApp: { ...good, server: " " } }], ["harbour.tides", {}], ["harbour.tides", null],
  ["mcp__claude_ai_Tide_Tables__tides", { t3McpApp: { ...good, server: "claude.ai Tide  Tables " } }],
  ["mcp__a_b__t_o", { t3McpApp: { ...good, server: "a.b", tool: "t o" } }],
  ["harbour.tides", { t3McpApp: { ...good, prefersBorder: false, permissions: {},
    csp: { connectDomains: ["https://a.example", "*", "https://*.b.example:8", "ftp://c", "https://d.example/path", "'self'", "WSS://E"], frameDomains: [] } } }],
  ...[{ clipboardWrite: {}, camera: {} }, { clipboardWrite: true }, { camera: {} }, "clipboardWrite", null]
    .map((permissions) => ["harbour.tides", { t3McpApp: { ...good, permissions } }]),
].map(([name, value]) => ({ name, output: value, app: output.mcpAppFromToolItem({ toolName: name, output: value }) ?? null }));

const theme = { "--background": "#000", "--card": "#111", "--info": "", "--radius": "8px", "--font-mono": "m", "--unknown": "x" };
const written = {
  app: APP, context: CONTEXT, conversations, outputs,
  heights: [0, 79, 80.4, 432.5, 2000, 2001, -5, 1e9].map((h) => [h, shared.clampMcpAppHeight(h)]),
  theme, variables: host.mcpAppStyleVariables(theme),
};
const here = new URL("expected", import.meta.url).pathname;
mkdirSync(here, { recursive: true });
writeFileSync(join(here, "mcp_frame.json"), `${JSON.stringify(written)}\n`);
