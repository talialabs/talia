// Writes tests/fixtures/apps.json: what upstream makes of MCP apps' tools and
// documents, for the rules talia-claude has in `src/apps.rs`.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { adapters, bare, crate, exposing, load } from "./upstream.mjs";

const adapter = `${adapters}/ClaudeAdapter.ts`;
exposing(adapter, [
  "claudeMcpServerPrefixOverlaps",
  "findClaudeMcpTool",
  "claudeRulesMayCoverMcpTools",
  "claudeMcpToolForApps",
  "claudeMcpCallToolResult",
]);
const claude = await load(adapter);
const shared = await load("packages/shared/src/mcpApp.ts");
const { snapshotMcpApp } = await load("apps/server/src/mcpApps/McpAppSnapshot.ts");
const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");

const meta = [
  undefined,
  null,
  {},
  { ui: { resourceUri: "ui://show/card" } },
  { "ui/resourceUri": "ui://flat" },
  { ui: { resourceUri: null }, "ui/resourceUri": "ui://flat" },
  { ui: { resourceUri: 4 }, "ui/resourceUri": "ui://flat" },
  { ui: { resourceUri: "https://elsewhere" } },
  { ui: { resourceUri: `ui://${"a".repeat(4091)}` } },
  { ui: { resourceUri: `ui://${"a".repeat(4092)}` } },
];

const tool = (name, more = {}) => ({ name, ...more });
const statuses = [
  { name: "weather", status: "connected", tools: [tool("show"), tool("a.b"), tool("a_b")] },
  { name: "other", status: "connected", tools: [tool("show")] },
  { name: "a", status: "connected", tools: [tool("b__c")] },
  { name: "a__b", status: "needs-auth", tools: [tool("c")] },
  { name: "claude.ai My  Docs", status: "connected", tools: [tool("find")] },
  { name: "ü", status: "connected", tools: [tool("π")] },
];
const called = [
  "mcp__weather__show",
  "mcp__weather__a_b",
  "mcp__weather__gone",
  "mcp__a__b__c",
  "mcp__claude_ai_My_Docs__find",
  "mcp_____",
  "Bash",
];

const rule = (behavior, rule, notInEffect) => ({
  behavior,
  rule,
  ...(notInEffect === undefined ? {} : { notInEffect }),
});
const rules = [
  [],
  [rule("allow", "mcp__weather__show")],
  [rule("ask", "mcp__weather")],
  [rule("deny", "mcp__weather__show(x)")],
  [rule("deny", "*")],
  [rule("deny", "Bash(mcp__*)")],
  [rule("deny", "Bash"), rule("ask", "mcp__x", true)],
  [rule("deny", "mcp__x", false)],
];
const annotated = [
  tool("plain"),
  tool("full", {
    description: "Shows it",
    _meta: { ui: { resourceUri: "ui://x" } },
    annotations: { readOnly: true, destructive: false, openWorld: true },
  }),
  tool("writes", { annotations: { readOnly: false, destructive: true } }),
];

const results = [
  "text",
  [{ type: "text", text: "a" }],
  { content: "b", structuredContent: { n: 1 }, isError: false, _meta: { k: 1 } },
  { content: [{ type: "text", text: "c" }], isError: true, extra: 1 },
  { structuredContent: null },
  { content: 4 },
  null,
];

const policies = [
  undefined,
  {},
  { connectDomains: [] },
  {
    connectDomains: ["https://api.example.com", "wss://*.example.com:443", "HTTP://UP.example"],
    resourceDomains: ["https://cdn.example.com", "data:", "https://a.example.com/path", "'self'"],
    frameDomains: ["https://frame.example.com:123456", "https://ok.example.com:80"],
    baseUriDomains: ["ftp://no.example.com", "https://.bad", `https://${"a".repeat(250)}`],
  },
  { resourceDomains: Array.from({ length: 40 }, (_, n) => `https://d${n}.example.com`) },
  { resourceDomains: "https://not-a-list.example.com", other: ["https://x.example.com"] },
];

const pages = [
  "<p>hi</p>",
  "<!DOCTYPE html><html></html>",
  "\uFEFF\n  <!doctype html PUBLIC \"x\">\n<p></p>",
  "<!doctype",
  "<!-- c --><!doctype html>",
  "é<!doctype html>",
];

const asked = [
  undefined,
  null,
  {},
  { camera: {}, clipboardWrite: {}, extra: {}, microphone: true },
  { geolocation: [] },
];

const mime = "text/html;profile=mcp-app";
const contents = [
  [],
  [{ uri: "ui://x", mimeType: "text/html", text: "<p>no</p>" }],
  [{ uri: "ui://other", mimeType: mime, text: "<p>other</p>" }],
  [{ uri: "ui://x", mimeType: "Text/HTML; profile=mcp-app", text: "<p>spaced</p>" }],
  [{ mimeType: mime, text: "  " }, { mimeType: mime, text: "<p>second</p>" }],
  [{ uri: "ui://x", mimeType: mime, blob: Buffer.from("<p>blob é</p>").toString("base64") }],
  [{ uri: "ui://x", mimeType: mime, blob: "PHA+ aGk8 L3A+\n" }],
  [{ uri: "ui://x", mimeType: mime, blob: "PHA-aGk_L3A" }],
  [
    {
      uri: "ui://x",
      mimeType: mime,
      text: "<p>meta</p>",
      _meta: {
        ui: {
          csp: { connectDomains: ["https://api.example.com"] },
          permissions: { camera: {} },
          prefersBorder: false,
        },
      },
    },
  ],
  [{ uri: "ui://x", mimeType: mime, text: "<p></p>", _meta: { ui: { prefersBorder: "yes" } } }],
  [{ uri: "ui://x", mimeType: mime, text: "a".repeat(5 * 1024 * 1024 + 1) }],
];

const folder = fs.mkdtempSync(path.join(os.tmpdir(), "apps-"));
const snapshots = [];
for (const [index, given] of contents.entries()) {
  const reference = await Effect.runPromise(
    snapshotMcpApp({
      attachmentsDir: folder,
      threadId: "Thread:One",
      server: "weather",
      tool: "show",
      resourceUri: "ui://x",
      contents: given,
    }).pipe(Effect.provide(NodeServices.layer)),
  );
  let html = null;
  if (reference !== undefined) {
    html = fs.readFileSync(path.join(folder, `${reference.attachmentId}.html`), "utf8");
    reference.attachmentId = reference.attachmentId.replace(/-[0-9a-f-]{36}-/, "-<uuid>-");
  }
  // The oversized one is made again by the test, not stored.
  const kept = index === contents.length - 1 ? "oversized" : given;
  snapshots.push({ contents: kept, reference: reference ?? null, html });
}
fs.rmSync(folder, { recursive: true, force: true });

const made = {
  resourceUri: meta.map((given) => ({
    meta: given ?? null,
    uri: shared.mcpAppToolResourceUri(given) ?? null,
  })),
  statuses,
  overlaps: statuses.map(({ name }) => claude.claudeMcpServerPrefixOverlaps(statuses, name)),
  findTool: called.map((name) => {
    const found = claude.findClaudeMcpTool(statuses, name);
    return { name, found: found ? [found.server, found.tool.name] : null };
  }),
  rules: rules.map((given) => ({
    rules: given,
    deny: claude.claudeRulesMayCoverMcpTools(given, ["deny"]),
    askOrDeny: claude.claudeRulesMayCoverMcpTools(given, ["ask", "deny"]),
    tools: annotated.map((one) => claude.claudeMcpToolForApps(one, given)),
  })),
  annotated,
  unread: annotated.map((one) => claude.claudeMcpToolForApps(one, null)),
  results: results.map((given) => ({ given, result: claude.claudeMcpCallToolResult(given) })),
  pages: policies.flatMap((given, at) => {
    const csp = shared.readMcpAppCsp(given);
    const html = at === 3 ? pages : pages.slice(0, 2);
    return html.map((page) => ({
      csp: given ?? null,
      html: page,
      made: shared.injectMcpAppCsp(page, csp),
    }));
  }),
  permissions: asked.map((given) => ({
    given: given ?? null,
    permissions: shared.readMcpAppPermissions(given) ?? null,
  })),
  snapshots,
};
fs.writeFileSync(`${crate}tests/fixtures/apps.json`, `${JSON.stringify(made, null, 1)}\n`);
