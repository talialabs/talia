// What upstream keeps of a tool call when its output is deleted (`expireToolItemOutput` of
// 82b9c8121, which is after the pin). Writes expired.json beside it. The cases are invented.
//
//   git -C <newer checkout> show 82b9c8121:apps/server/src/orchestration-v2/toolItemStorage.ts > <file>
//   TALIA_STORAGE=<file> TALIA_UPSTREAM=<the pin> node expire.mjs
//
// The file runs with the pin's packages, which have all it needs.

import * as NodeFS from "node:fs";
import { registerHooks } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const storage = pathToFileURL(NodePath.resolve(process.env.TALIA_STORAGE)).href;
const beside = pathToFileURL(NodePath.join(process.env.TALIA_UPSTREAM, "apps/server/src/orchestration-v2/beside.ts")).href;
registerHooks({
  resolve: (name, context, next) =>
    next(name, context.parentURL === storage ? { ...context, parentURL: beside } : context),
});
const { expireToolItemOutput } = await import(storage);

const command = (input, output, over = {}) => ({ type: "command_execution", status: "completed", input, output, ...over });
const tool = (toolName, input, output, over = {}) => ({ type: "dynamic_tool", status: "completed", toolName, input, output, ...over });
const counted = (length) => Array.from({ length: Math.ceil(length / 8) }, (_, i) => String(i).padStart(7, "0")).join(" ").slice(0, length);
const cat = "\u{1F408}";
const image = { type: "image", mimeType: "image/png", data: "A".repeat(5000) };

const items = [
  command("ls", "a\nb\n", { exitCode: 0 }),
  command("ls", undefined),
  command("ls", counted(2000)),
  command("ls", counted(2001), { exitCode: 0 }),
  // Both cuts go through a character of two halves.
  command("ls", cat + counted(1999)),
  command(counted(2015) + cat.repeat(20) + counted(2015), "x"),
  command(counted(2016) + "ä" + counted(2100), "x"),
  command(counted(4096), "x"),
  command(counted(4097), "x"),
  // Only its lost start says that it failed.
  command("make", `Process exited with code 2\n${counted(3000)}`),
  command("make", `${counted(3000)}\nProcess exited with code 2`),
  command("make", counted(3000), { outputIndicatesFailure: true }),
  command("make", counted(3000), { outputIndicatesFailure: true, exitCode: 1 }),
  tool("read", { file_path: "/a.rs" }, counted(5000)),
  tool("Write", { file_path: "/a.rs", content: counted(5000) }, "done"),
  tool("Edit", { deep: [{ more: [counted(4200), 1, null, true] }] }, { ok: true }),
  tool("look", { picture: image, words: counted(4200) }, { content: [image] }),
  tool("mcp__t3-code__html_render", {}, { htmlRender: { attachmentId: "page", title: "Plan" }, more: counted(5000) }),
  tool("mcp__t3-code__t3_thread_launch", { title: "x" }, JSON.stringify({ threadId: "thread:made", more: counted(300) })),
  tool("mcp__t3-code__delegate_task", { task: counted(5000) }, { content: [{ type: "text", text: JSON.stringify({ taskId: "node:1", childThreadId: "thread:2", status: "completed" }) }] }),
  tool(null, counted(5000), null),
  tool("none", {}, undefined),
];

const recorded = items.map((item) => ({ item, expired: expireToolItemOutput(item) }));
const here = NodePath.dirname(fileURLToPath(import.meta.url));
NodeFS.writeFileSync(NodePath.join(here, "expired.json"), `[\n${recorded.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`);
