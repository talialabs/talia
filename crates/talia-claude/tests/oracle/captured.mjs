// Runs upstream's providerMessageTextWithAttachmentPaths on made-up captured
// windows and records into tests/fixtures/captured.json what a provider is sent.
import * as fs from "node:fs";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Schema = await bare("effect/Schema");
const { ChatAttachment } = await bare("@t3tools/contracts");
const { providerMessageTextWithAttachmentPaths } = await load(
  "packages/provider-core/src/server/attachmentPrompt.ts",
);
const decode = Schema.decodeUnknownSync(ChatAttachment);

const node = (role, extra = {}, children = []) => ({
  role,
  bounds: null,
  children,
  ...extra,
});
const at = (x, y, width, height) => ({ x, y, width, height });
const tree = (root, truncated = false) => ({
  format: "element-tree",
  coordinateSpace: "captured-image",
  imageSize: { width: 800, height: 600 },
  truncated,
  root,
});
const flat = (text, truncated = false) => ({ format: "flat-text", text, truncated });
const image = (id, source) => ({
  type: "image",
  id,
  name: `${id}.png`,
  mimeType: "image/png",
  sizeBytes: 10,
  ...(source === undefined
    ? {}
    : {
        source: {
          kind: "snap-shot",
          capturedAt: "2026-01-01T00:00:00.000Z",
          appName: "Editor",
          windowTitle: "notes.txt — Editor",
          ...source,
        },
      }),
});
const file = { type: "file", id: "one-file", name: "a.txt", mimeType: "text/plain", sizeBytes: 3 };

const window = node("window", { name: "Notes", bounds: at(0, 0, 800, 600) }, [
  node("button", {
    name: "Close",
    description: "  close THE   window ",
    bounds: at(1, 1, 20, 20),
    actions: ["press", "focus"],
  }),
  node("button", { name: "Save", description: "Saves", actions: ["press"] }),
  node("static_text", { name: "Notes" }),
  node("heading", { name: "Notes", value: "v" }),
  node("group", {}, [node("static_text", { name: "inside a group" }), node("separator")]),
  node("group", { name: "Notes" }, [node("link", { name: "Notes" })]),
  node("group", {}, [node("group", {}, [node("tab_group", {}, [node("tab", { name: "One" })])])]),
  node("separator"),
  node("separator", { name: "rule" }),
  node("tab_group"),
  node("checkbox", {
    name: "Wrap",
    state: { checked: "mixed", enabled: true, focused: false },
    actions: ["press"],
  }),
  node("list", {}, [node("static_text", {}), node("static_text", { name: "row", value: "1" })]),
]);

const cases = [
  { name: "no source", text: "look", attachments: [image("one-image")] },
  { name: "no accessibility", text: "look", attachments: [image("one-image", {})] },
  {
    name: "a window without a title",
    text: "",
    attachments: [image("one-image", { windowTitle: "" })],
  },
  {
    name: "accessible text alone",
    text: "look",
    attachments: [image("one-image", { accessibleText: 'a "quoted"\nline ' })],
  },
  {
    name: "flat text, cut",
    text: "look",
    attachments: [
      image("one-image", { accessibleText: "old", accessibility: flat("new <\u2028>", true) }),
    ],
  },
  {
    name: "a tree",
    text: "look",
    attachments: [image("one-image", { accessibility: tree(window, true) })],
  },
  {
    name: "a tree without places",
    text: "look",
    attachments: [
      image("one-image", {
        accessibility: tree(
          node("window", { bounds: at(0, 0, 800, 600) }, [
            node("static_text", {}),
            node("button", { name: "Go", actions: ["press"] }),
          ]),
        ),
      }),
    ],
  },
  {
    name: "a root that is smaller than the picture",
    text: "look",
    attachments: [
      image("one-image", {
        accessibility: tree(node("group", { bounds: at(0, 0, 800, 599) })),
      }),
    ],
  },
  {
    name: "two windows and a file",
    text: "compare",
    attachments: [
      image("one-image", { accessibleText: "first" }),
      file,
      image("two-image", { appName: "Terminal", accessibleText: "second" }),
    ],
  },
  // Too long for both: what still fits is kept and the rest is said to be cut.
  {
    name: "a window that does not fit",
    text: "look",
    attachments: [
      image("one-image", { accessibility: flat("x".repeat(32_000)) }),
      image("two-image", { accessibility: flat("y".repeat(32_000)) }),
      image("three-image", { accessibility: flat("z".repeat(32_000)) }),
      image("four-image", { accessibility: flat("w".repeat(30_000)) }),
      image("five-image", { accessibleText: "short" }),
    ],
  },
  {
    name: "a text that leaves no room, counted as JavaScript counts",
    text: "𝄞".repeat(59_900),
    attachments: [image("one-image", { accessibleText: "gone" })],
  },
];

for (const testCase of cases) {
  testCase.sent = await Effect.runPromise(
    providerMessageTextWithAttachmentPaths({
      text: testCase.text,
      attachments: testCase.attachments.map((attachment) => decode(attachment)),
      resolveAttachmentPath: (attachment) =>
        `/attachments/${attachment.id}.${attachment.type === "image" ? "png" : "txt"}`,
    }),
  );
}
const out = path.join(crate, "tests/fixtures/captured.json");
// The long runs are written as `{{c*n}}`; the test writes them out again.
const short = (key, value) =>
  typeof value === "string"
    ? value.replace(/(.)\1{999,}/gu, (run, c) => `{{${c}*${run.length / c.length}}}`)
    : value;
fs.writeFileSync(out, `${JSON.stringify(cases, short, 1)}\n`);
console.log(`wrote ${cases.length} cases`);
