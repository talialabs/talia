// Writes expected/sent_message.json: which tool calls the web app shows as the agent's own words,
// and which words (`sentMessageFromToolItem`), for `src/sent_message.rs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withPackages } from "./web.mjs";

const PROGRAM = `export { sentMessageFromToolItem } from "./src/toolOutput.ts";`;

const NAMES = [
  "send_to_user", "mcp__t3-code__send_to_user", "mcp__t3_code__send_to_user", "t3-code.send_to_user",
  "t3-code_send_to_user", "t3-code-0a1b2c_send_to_user", "t3-code-thread_1_send_to_user", "t3-code-0a1b2c_html_render",
  "mcp__t3-code__send_to_user completed", "execute", "execute completed", "mcp__other__send_to_user", "send_to",
  "html_render",
];
const sentMessage = "Draft reply:\n\n> Thanks, **Thursday** works.";
const text = JSON.stringify({ sentMessage });
const OUTPUTS = [
  // As the wire has it, and in the envelopes of the providers.
  { sentMessage }, { structuredContent: { sentMessage }, content: [] }, { content: text },
  { content: [{ type: "text", text }] }, [{ type: "text", text }], text,
  { content: [{ type: "text", text }], isError: true }, { sentMessage, isError: true }, { sentMessage, error: "No" },
  { sentMessage: " \n " }, { sentMessage: 4 }, {}, "Sent.", null,
  { sentMessage: "a".repeat(4000) }, { sentMessage: "a".repeat(4001) },
  // Two UTF-16 units each.
  { sentMessage: "🪔".repeat(2000) }, { sentMessage: "🪔".repeat(2001) },
];

await withPackages(async (dir) => {
  const folder = join(dir, "packages/shared");
  writeFileSync(join(folder, "web_sent.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(folder, "web_sent.ts")).href);
  // Every name with the first output, and every output with one name.
  const calls = [
    ...NAMES.map((toolName) => ({ toolName, output: OUTPUTS[0] })),
    ...OUTPUTS.slice(1).map((output) => ({ toolName: NAMES[1], output })),
  ];
  const cases = calls.map((call) => ({ ...call, sent: web.sentMessageFromToolItem(call) ?? null }));
  const lines = cases.map((one) => `  ${JSON.stringify(one)}`).join(",\n");
  writeFileSync(new URL("expected/sent_message.json", import.meta.url), `[\n${lines}\n]\n`);
});
