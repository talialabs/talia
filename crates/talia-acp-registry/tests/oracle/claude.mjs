// Writes tests/fixtures/claude.json: what upstream makes of the calls of Claude
// over ACP (`claudeAcp.ts`).
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const claude = await load("packages/provider-acp-registry/src/server/claudeAcp.ts");

const inputs = [
  undefined,
  {},
  { description: "No prompt yet" },
  { prompt: "Look." },
  { prompt: "Look.", description: "Look around", model: "haiku" },
  { prompt: "Look.", run_in_background: true },
  { prompt: "Look.", run_in_background: false },
  { prompt: "Look.", description: 4 },
  { prompt: "Look.", model: null },
  { prompt: "Look.", run_in_background: "yes" },
  { prompt: 4 },
];
const metas = [undefined, { claudeCode: { toolResponse: { isAsync: true } } }];
const calls = [];
const add = (name, rawInput, status, meta) => {
  const tool = {
    toolCallId: "t",
    ...(status === null ? {} : { status }),
    data: { name, rawInput, ...(meta ? { meta } : {}) },
  };
  calls.push({
    name,
    ...(rawInput === undefined ? {} : { rawInput }),
    status,
    ...(meta ? { meta } : {}),
    report: claude.extractClaudeSubagentUpdate(tool) ?? null,
    provisional: claude.isClaudeProvisionalSubagentTool(tool),
  });
};
for (const rawInput of inputs) {
  for (const status of [null, "pending", "inProgress", "completed", "failed"]) {
    add("Agent", rawInput, status);
  }
}
for (const status of ["inProgress", "completed", "failed"]) {
  for (const meta of metas) add("Task", { prompt: "Look." }, status, meta);
}
add("Read", { prompt: "Look." }, "completed");

fs.writeFileSync(`${crate}tests/fixtures/claude.json`, `${JSON.stringify(calls, null, 1)}\n`);
