// What upstream makes of a snapshot's words: what it hides, and how it cuts
// what the agent reads. The unit tests of `src/browser/masking.rs` and
// `src/tools/snapshot.rs` hold talia to them.
import { readFileSync, writeFileSync } from "node:fs";
import * as path from "node:path";

const source = (file: string) =>
  readFileSync(path.join(process.env.TALIA_UPSTREAM!, "apps/server/src", file), "utf8");

/** From the first mark up to the second. */
const slice = (text: string, from: string, to: string) => {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`not found: ${from} .. ${to}`);
  return text.slice(start, end);
};

// None of these is exported, so they are read from the source.
const page = source("preview/ServerBrowserPage.ts");
const server = source("mcp/McpHttpServer.ts");
const parts = [
  slice(page, "const MASKED_VALUE", "// The broker waits 15s"),
  slice(page, "/** Short values need word boundaries", "/** Chromium sizes the capture"),
  slice(server, "export const MAX_SNAPSHOT_TEXT_BYTES", "export class PreviewScreenshotSaveError")
    .replace(/const encodeJsonText = [^;]*;/, "const encodeJsonText = JSON.stringify;"),
  "export { dottedPattern, maskTree, withoutTreeDataPayloads, boundSnapshotMetadata };",
];
const file = path.join(process.env.HOME!, "snapshot-parts.ts");
writeFileSync(file, parts.join("\n"));
const theirs = await import(file);

const hiding = [
  { values: ["hunter2"], text: "- textbox \"Secret\" [ref=e2]: hunter2\n- text: hunter2x, 'hunter2'" },
  { values: ["textbox", "ref", "a\"b", "42"], text: "  - textbox \"textbox 42\" [ref=e42] [box=42,0,9,9]: a\\\"b 42 x42" },
  { values: ["it's", "two\nlines", "bell\u0007"], text: "- 'textbox \"it''s: a\" [ref=e1]': two\\nlines bell\\x07\n- /it's/ [ref=f1e3]: it''s" },
  { values: ["aa", "aaa bbb", "ü"], text: "- generic [active] [ref=e1] [cursor=pointer] [box=-1,2,3,4]: aaa bbb aa aaaa ü üx" },
].map(({ values, text }) => {
  const dotted = theirs.dottedPattern(values);
  return { values, text, tree: theirs.maskTree(text, dotted), plain: text.replace(dotted, "••••••••") };
});

const trees = [
  "- link \"a\" [ref=e1]:\n  - /url: data:text/html,<p>secret</p>\n  - /url: \"data:image/png;base64,AAAA\"",
  "  - /url: http://x.test/?data:1,2\n- text: data:text/plain,kept",
].map((tree) => ({ tree, without: theirs.withoutTreeDataPayloads(tree) }));

const messages = [
  "Refused to load data:image/png;base64,AAAA because of the policy",
  "metadata:a,b and data: alone",
  "Not allowed to navigate top frame to data URL: DATA:text/html,<b>x",
].map((message) => ({
  message,
  text: theirs.consoleText({ args: () => [], text: () => message }),
}));

const entry = (length: number) => ({ level: "log", text: "x".repeat(length), timestamp: "t" });
const metadata = (more: object) => ({
  url: "http://localhost/",
  title: "t",
  loading: false,
  visibleText: "",
  consoleEntries: [],
  networkEntries: [],
  actionTimeline: [],
  screenshot: { mimeType: "image/png", width: 1, height: 1 },
  accessibilityTree: "",
  ...more,
});
// Each case says how often its long parts repeat, not the parts themselves.
const bounds = [
  { visible: 10, tree: 10, logs: 1, length: 10, title: 1 },
  { visible: 30_000, tree: 30_000, logs: 50, length: 600, title: 1 },
  { visible: 9_000, tree: 12_000, logs: 3, length: 20, title: 3_000 },
  { visible: 8_000, tree: 30_000, logs: 0, length: 0, title: 1 },
  { visible: 2_500, tree: 25_000, logs: 40, length: 400, title: 1 },
].map((shape) => {
  const bounded = theirs.boundSnapshotMetadata(
    metadata({
      title: "é".repeat(shape.title),
      visibleText: "😀".repeat(shape.visible / 2),
      accessibilityTree: "a".repeat(shape.tree),
      consoleEntries: Array.from({ length: shape.logs }, () => entry(shape.length)),
      networkEntries: Array.from({ length: shape.logs }, () => entry(shape.length)),
    }),
  );
  return {
    shape,
    omitted: bounded.omitted,
    bytes: Buffer.byteLength(bounded.text, "utf8"),
    keys: Object.keys(bounded.value),
    visible: bounded.value.visibleText.length,
    tree: bounded.value.accessibilityTree.length,
    logs: [bounded.value.consoleEntries.length, bounded.value.networkEntries.length],
  };
});

writeFileSync(
  path.join(process.argv[2]!, "snapshot.json"),
  `${JSON.stringify({ hiding, trees, messages, bounds }, null, 1)}\n`,
);
