// Writes tests/fixtures/rules.json: what upstream's own functions make of
// launch arguments, models, commands and tool results.
import * as fs from "node:fs";
import { crate, exposing, load } from "./upstream.mjs";

const base = "packages/provider-pi/src/server/";
exposing(`${base}adapter.ts`, ["piToolOutput", "piUiResponse", "piQuestion", "piAskUserSingleSelectQuestion"]);
const injection = await load(`${base}mcpInjection.ts`);
const models = await load(`${base}modelCapabilities.ts`);
const commands = await load(`${base}commands.ts`);
const adapter = await load(`${base}adapter.ts`);

const launchArgs = [
  "",
  "  ",
  "--model anthropic/claude-x",
  "--provider anthropic --model claude-x",
  "--provider anthropic",
  "--model=claude-x --thinking=high",
  "--session /tmp/a.jsonl",
  "--session=/tmp/a.jsonl",
  "-c",
  "--mode json",
  "-- do this",
  "do this",
  "--my-flag value --other=1 --last",
  "--my-flag @file",
  "-x",
  "--api-key",
  "--extension '/tmp/with space/e.ts' --no-approve -nc",
  "--system-prompt \"say \\\"hi\\\"\"",
];

const launches = [
  { launchArgs: ["--model", "a/b"], sessionPath: "/s.jsonl", runtimeMode: "approval-required" },
  { launchArgs: [], runtimeMode: "full-access" },
  { launchArgs: ["--extension", "/x/pi-t3-mcp-extension.ts"], runtimeMode: "auto" },
  { launchArgs: ["--offline"], ephemeral: true, shortLived: true },
  {
    launchArgs: ["--tools", "read", "-e", "/y.ts", "--no-builtin-tools", "--approve"],
    ephemeral: true,
    shortLived: true,
    disableExtensions: true,
    disableTools: true,
  },
];

const inherited = {
  PATH: "/bin",
  T3_MCP_URL: "old",
  T3_MCP_BEARER_TOKEN: "old",
  T3_MCP_BROWSER_TOOLS: "1",
  T3_PI_MCP_EXTENSION_PATH: "old",
};

const modelInputs = [
  {},
  { reasoning: false },
  { reasoning: true },
  { reasoning: true, thinkingLevelMap: { off: null, xhigh: "x", max: null } },
  { reasoning: true, thinkingLevelMap: { low: null, medium: null, high: null } },
  { api: "anthropic-messages", id: "claude-opus-5-5", reasoning: true },
  { api: "openai", id: "claude-opus-5-5" },
  {
    serviceTiers: [
      { id: "priority", name: "Priority", description: "Faster" },
      { id: "priority", name: "Twice" },
      { id: "default", name: "No" },
      { id: " ", name: "Blank" },
      { id: "flex", name: " " },
    ],
  },
  { serviceTiers: [] },
];
const thinkingDefaults = [undefined, "off", "minimal", "high", "xhigh", "max", "nonsense"];

const commandInputs = [
  null,
  { commands: [] },
  {
    commands: [
      { name: "review", description: " Review the diff ", source: "extension" },
      { name: "compact", description: "theirs", source: "extension" },
      { name: "skill:pdf", source: "skill", description: "PDFs", sourceInfo: { path: "/s/pdf", scope: "global" } },
      { name: "skill:", source: "skill" },
      { name: "plain", source: "skill", location: "Workspace", displayName: "Plain", interface: { shortDescription: "s" } },
      { name: "", source: "prompt" },
      { name: "  ", source: "prompt" },
    ],
  },
];

const compactInputs = ["/compact", " /compact ", "/compact keep the plan", "/compaction", "/compact\nfoo", "compact", "/compact  "];

const toolOutputs = [
  ["bash", undefined],
  ["read", { content: [{ type: "text", text: "a" }, { type: "text", text: "b" }] }],
  ["x", { content: "plain" }],
  ["x", { content: [] }],
  ["x", { content: [{ type: "text", text: "a" }], structuredContent: "a" }],
  ["x", { content: [{ type: "text", text: "a" }], structuredContent: { n: 1 } }],
  ["x", { content: [{ type: "image", data: "AA==", mimeType: "image/png" }] }],
  [
    "mcp__s__t",
    { content: [{ type: "text", text: "a" }], details: { server: "s", tool: "t" }, structuredContent: { content: [], structuredContent: { k: true } } },
  ],
  ["x", { content: [{ type: "text", text: "a" }], structuredContent: { big: "y".repeat(70_000) } }],
];

// ask_user_question: the calls as a model writes them, and the dialog the
// extension shows for one of their questions.
const option = { label: "Docker", description: "Compose projects" };
const other = { label: " Home\r\nAssistant ", description: "  " };
const long = { label: "Long", description: "d", preview: `${"p".repeat(598)}\u{1f600}tail` };
const lines = ["1. Docker — Compose projects", "2.  Home\nAssistant  —   "];
const asked = (question, extra = {}) => ({ question, options: [option, other], ...extra });
const dialog = (title, options = [...lines, "3. Type something."]) => ({ title, options });
const askCases = [
  [{ questions: [asked("Which?")] }, dialog("Which?")],
  [{ questions: [asked("Which?", { header: "Area" })] }, dialog("[Area] Which?")],
  [{ questions: [asked("Which?", { header: "" })] }, dialog("Which?")],
  [{ questions: [asked("Which?", { header: "  " })] }, dialog("[  ] Which?")],
  [{ questions: [asked("Which?", { header: "Area" })] }, dialog("Which?")],
  [{ questions: JSON.stringify([asked("Which?")]) }, dialog("Which?")],
  [{ questions: [JSON.stringify({ question: "Which?", options: JSON.stringify([option, JSON.stringify(other)]) })] }, dialog("Which?")],
  [{ questions: "not json" }, dialog("Which?")],
  [{ questions: [asked("Which?", { multiSelect: true })] }, dialog("Which?")],
  [{ questions: [asked("Which?", { multiSelect: "true" })] }, dialog("Which?")],
  [{ questions: [asked("   ")] }, dialog("   ")],
  [{ questions: [asked(" Which?\r\nReally? ")] }, dialog(" Which?\nReally? ")],
  [{ questions: [asked("Which?")] }, dialog("Which?", lines)],
  [{ questions: [asked("Which?")] }, dialog("Which?", ["3. Type something."])],
  [{ questions: [asked("Which?")] }, dialog("Which?", [lines[1], lines[0], "3. Type something."])],
  [{ questions: [asked("Which?")] }, dialog("Which? more")],
  [{ questions: [{ question: "Which?", options: [option, long] }] }, dialog(`Which?\n\n--- 2. Long preview ---\n${long.preview.slice(0, 600)}`, [lines[0], "2. Long — d", "3. Type something."])],
  [{ questions: [{ question: "Which?", options: [{ description: "x" }, "bare"] }] }, dialog("Which?", ["1. undefined — x", "2. undefined — undefined", "3. Type something."])],
  [{ questions: [asked("Other?"), asked("Which?")] }, dialog("Which?")],
  [{ other: true }, dialog("Which?")],
];

const launchOut = launches.map((input) => ({
  input,
  out: injection.buildPiRpcLaunch({
    ...input,
    environment: inherited,
    mcpSession: undefined,
    extensionPath: input.disableExtensions ? undefined : "/x/pi-t3-mcp-extension.ts",
  }),
}));
const withMcp = injection.buildPiRpcLaunch({
  launchArgs: [],
  environment: inherited,
  extensionPath: "/x/pi-t3-mcp-extension.ts",
  mcpSession: {
    endpoint: "http://127.0.0.1:1/mcp",
    authorizationHeader: "Bearer secret",
    capabilities: new Set(["preview"]),
  },
  runtimeMode: "auto-accept-edits",
});

const out = {
  launchArgs: launchArgs.map((input) => ({ input, out: injection.resolvePiLaunchArgs(input) })),
  launches: launchOut,
  withMcp,
  models: modelInputs.flatMap((model) =>
    thinkingDefaults.map((level) => ({
      model,
      level: level ?? null,
      out: models.piModelCapabilities(model, level),
    })),
  ),
  commands: commandInputs.map((input) => ({ input, out: commands.parsePiDiscoveredCommands(input) })),
  compact: compactInputs.map((input) => ({ input, out: commands.parsePiCompactCommand(input) })),
  askUser: askCases.map(([args, event]) => ({
    args,
    event,
    out: adapter.piAskUserSingleSelectQuestion("ui-1", event.title, event, new Map([["call", args]])) ?? null,
  })),
  toolOutputs: toolOutputs.map(([tool, result]) => ({
    tool,
    result: result ?? null,
    out: adapter.piToolOutput(result, tool) ?? null,
  })),
};
fs.writeFileSync(`${crate}tests/fixtures/rules.json`, `${JSON.stringify(out, null, 2)}\n`);
process.exit(0);
