// Writes expected/device-hub.json: what the redesigned web app makes of what a device hub says
// (element frames, the app in front, the event log), from its own code with a made-up hub. Needs
// `. scripts/upstream-env.sh`, then `node device_hub.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const PATH = "apps/web/src/components/device/deviceHubApi.ts";
const source = execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${PATH}`], {
  encoding: "utf8",
});
// The module as it stands, without what it imports: the hub is made up below.
const own = `const withDeviceHubQuery = (url) => url;\n${source.replace(/^import .*$/gm, "")}`;
const folder = mkdtempSync(join(tmpdir(), "device-hub-"));
writeFileSync(join(folder, "api.ts"), own);

let answer;
let stream;
globalThis.fetch = async () => ({ ok: true, json: async () => answer });
globalThis.EventSource = class {
  addEventListener(_, listener) {
    stream = (data) => listener({ data: JSON.stringify(data) });
  }
  close() {}
};
const api = await import(pathToFileURL(join(folder, "api.ts")).href);
rmSync(folder, { recursive: true });
const target = (platform) => ({ access: { httpBase: "", credentials: false }, platform, deviceId: "d" });

const frame = (x, y, width, height) => ({ x, y, width, height });
const bounds = (left, top, right, bottom) => ({ left, top, right, bottom });
const TREES = {
  ios: [
    [
      {
        frame: frame(0, 0, 400, 800),
        children: [
          { frame: frame(40, 80, 200, 40), AXLabel: "Lamp", type: "Button", AXUniqueId: "lamp" },
          { frame: frame(0, 0, 400.2, 800), AXLabel: "covers" },
          { frame: frame(10, 10, 0, 40) },
          { AXLabel: "no frame", children: [{ frame: frame(1, 1, 1, 1) }] },
          { frame: frame(100, 400, 100, "x"), children: [{ frame: frame(1, 2, 3, 4), type: 5 }] },
          { frame: frame(200, 600, 100, 100), children: [{ frame: frame(200, 600, 50, 50) }] },
        ],
      },
    ],
    [],
    [{ frame: frame(0, 0, 0.5, 0) }, { frame: frame(0, 0, 2, 2) }],
    { error: "Not ready." },
    Array.from({ length: 510 }, () => ({ frame: frame(0, 0, 1, 2) })),
  ],
  android: [
    {
      nodes: [
        { bounds: bounds(0, 0, 1000, 2000), id: "root" },
        { bounds: bounds(100, 200, 300, 260), id: 7, text: "Lamp", className: "android.widget.Button" },
        { bounds: bounds(0, 0, 990, 1900), id: "nearly all", text: "all" },
        { bounds: bounds(0, 0, 990, 1000), id: "half", contentDescription: "Sea" },
        { bounds: bounds(10, 10, 20, 20), clickable: true },
        { bounds: bounds(10, 10, 20, 20), clickable: "true" },
        { bounds: { left: 50 }, id: null, text: "no size", clickable: true },
        { id: "no bounds", text: "lost" },
      ],
    },
    { nodes: [] },
    { error: 5 },
    [],
  ],
};
const trees = [];
for (const [platform, list] of Object.entries(TREES)) {
  for (const payload of list) {
    answer = payload;
    const { elements } = await api.fetchDeviceAxTree(target(platform));
    // The long list is told by how many of it are kept.
    const long = Array.isArray(payload) && payload.length > 100;
    trees.push({ platform, payload, elements: long ? elements.length : elements });
  }
}

const front = [];
let app = "unchanged";
api.subscribeDeviceForeground(target("ios"), (next) => (app = next === null ? null : next.id));
for (const data of [
  { bundleId: "a.b", pid: 3 }, { bundleId: null }, { bundleId: "" }, {}, { bundleId: 4 }, null, 7, [],
]) {
  app = "unchanged";
  stream(data);
  front.push({ data, app });
}

let log = [];
api.subscribeDeviceEventLog(target("ios"), (incoming, reset) => {
  log = api.appendDeviceEventLog(log, incoming, reset);
});
const entry = (id) => ({ id, timestamp: "2026-12-22T10:00:00.000Z", kind: "tap", summary: `tap ${id}` });
const BATCHES = [
  { event: entry(1) },
  { events: [entry(2), { id: "no" }, { id: 3, msg: "said" }, 5] },
  { event: { id: 4, summary: 9 } },
  { event: null },
  { other: 1 },
  { events: Array.from({ length: 99 }, (_, at) => entry(10 + at)) },
  { event: entry(200) },
  { event: entry(201) },
  { events: [] },
];
const events = BATCHES.map((data) => {
  stream(data);
  return { data, log: log.map(({ id, timestamp, summary }) => [id, timestamp, summary]) };
});

mkdirSync(new URL("./expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("./expected/device-hub.json", import.meta.url),
  `${JSON.stringify({ trees, front, events })}\n`,
);
