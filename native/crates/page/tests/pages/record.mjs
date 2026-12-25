// Writes beside each page here what Chromium makes of it: where every element is, and what the
// page's own script says in `<pre id="said">`. A page may first have something done to it: what its
// comment `<!-- acts: ... -->` says, one after the other (`places.rs` does the same here).
//
//   node native/crates/page/tests/pages/record.mjs <chrome-headless-shell>
//
// The letters are Inter's, from the copy of Rune that cargo has, so that the tests need no font of
// the machine. Run it after a change of a page, or of the browser `crates/talia-preview` takes.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const here = import.meta.dirname;
const chrome = process.argv[2];
if (!chrome) throw new Error("say where the browser is");

const metadata = JSON.parse(
  execFileSync("cargo", ["metadata", "--format-version=1", "--offline"], {
    cwd: path.join(here, "../../../.."),
    maxBuffer: 1 << 28,
  }),
);
const fonts = metadata.packages.find((one) => one.name === "rune-text-fonts").manifest_path;
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "talia-pages-"));
// Pages get the letters as fonts of their own, whose lines are as tall as they are here. Those come
// too late for a script that measures or draws words, which finds the same ones as this browser's.
fs.mkdirSync(path.join(scratch, "fonts"));
const faces = [["Regular", 400], ["Medium", 500], ["SemiBold", 600]].map(([name, weight]) => {
  const bytes = fs.readFileSync(path.join(path.dirname(fonts), "assets", `Inter-${name}.ttf`));
  fs.writeFileSync(path.join(scratch, "fonts", `${name}.ttf`), bytes);
  const source = `url(data:font/ttf;base64,${bytes.toString("base64")})`;
  return `@font-face{font-family:Inter;font-weight:${weight};src:${source}}`;
});
const config = path.join(scratch, "fonts.conf");
fs.writeFileSync(
  config,
  `<?xml version="1.0"?><fontconfig><dir>${scratch}/fonts</dir><cachedir>${scratch}/cache</cachedir></fontconfig>`,
);
const child = spawn(
  chrome,
  ["--headless", "--remote-debugging-port=0", `--user-data-dir=${scratch}/profile`, "--no-sandbox", "--hide-scrollbars", "--force-device-scale-factor=2", "--font-render-hinting=none", "about:blank"],
  { stdio: ["ignore", "ignore", "pipe"], env: { ...process.env, FONTCONFIG_FILE: config } },
);
const address = await new Promise((resolve) => {
  let said = "";
  child.stderr.on("data", (data) => {
    said += data;
    const found = /ws:\S+/.exec(said);
    if (found) resolve(found[0]);
  });
});
const socket = new WebSocket(address);
await new Promise((resolve) => (socket.onopen = resolve));
let last = 0;
const waiting = new Map();
let loaded = () => {};
socket.onmessage = ({ data }) => {
  const message = JSON.parse(data);
  if (message.method === "Page.loadEventFired") loaded();
  waiting.get(message.id)?.(message);
  waiting.delete(message.id);
};
const send = (method, params = {}, sessionId) =>
  new Promise((resolve, reject) => {
    waiting.set(++last, ({ error, result }) => (error ? reject(new Error(JSON.stringify(error))) : resolve(result)));
    socket.send(JSON.stringify({ id: last, method, params, sessionId }));
  });

const { targetId } = await send("Target.createTarget", { url: "about:blank" });
const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
const page = (method, params) => send(method, params, sessionId);
await page("Page.enable");
await page("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });

const MEASURE = `document.fonts.ready.then(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => {
  const round = (value) => Math.round(value * 100) / 100;
  resolve(JSON.stringify({
    height: round(document.documentElement.getBoundingClientRect().height),
    places: [...document.querySelectorAll("body, body *")].map((one) => {
      const { x, y, width, height } = one.getBoundingClientRect();
      return [one.tagName.toLowerCase(), ...[x, y, width, height].map(round)];
    }),
    said: document.getElementById("said")?.textContent.split("\\n") ?? [],
  }));
}))))`;

let buttons = 0;
async function act(what) {
  const [kind, ...rest] = what.split(" ");
  if (kind === "key") {
    for (const type of ["rawKeyDown", "keyUp"]) {
      const windowsVirtualKeyCode = { ArrowRight: 39 }[rest[0]];
      await page("Input.dispatchKeyEvent", { type, key: rest[0], code: rest[0], windowsVirtualKeyCode });
    }
    return;
  }
  const [x, y] = rest.map(Number);
  if (kind === "down") buttons = 1;
  if (kind === "up") buttons = 0;
  const type = { move: "mouseMoved", down: "mousePressed", up: "mouseReleased" }[kind];
  const button = kind !== "move" || buttons ? "left" : "none";
  await page("Input.dispatchMouseEvent", { type, x, y, button, buttons, clickCount: kind === "move" ? 0 : 1 });
}

for (const file of fs.readdirSync(here).filter((name) => name.endsWith(".html"))) {
  const html = fs.readFileSync(path.join(here, file), "utf8");
  const name = path.basename(file, ".html");
  // The server names the fonts of its own machine; the tests give Inter for them, too.
  const text = html.replaceAll(/"Liberation (Sans|Mono)"/g, "Inter");
  const style = `<head><style>${faces.join("")}</style>`;
  fs.writeFileSync(path.join(scratch, file), text.replace("<head>", () => style));
  const widths = {};
  for (const width of [360, 728]) {
    await page("Emulation.setDeviceMetricsOverride", { width, height: 600, deviceScaleFactor: 0, mobile: false });
    const arrival = new Promise((resolve) => (loaded = resolve));
    await page("Page.navigate", { url: `file://${scratch}/${file}` });
    await arrival;
    const acts = /<!-- acts: (.*?) -->/.exec(html)?.[1].split(", ") ?? [];
    for (const one of acts) await act(one);
    const { result } = await page("Runtime.evaluate", { expression: MEASURE, awaitPromise: true, returnByValue: true });
    widths[width] = JSON.parse(result.value);
  }
  const lines = Object.entries(widths).map(([width, { height, places, said }]) => {
    const rows = (all) => all.map((one) => `   ${JSON.stringify(one)}`).join(",\n");
    const words = said.length ? `, "said": [\n${rows(said)}\n ]` : "";
    return ` "${width}": {"height": ${height}, "places": [\n${rows(places)}\n ]${words}}`;
  });
  fs.writeFileSync(path.join(here, `${name}.json`), `{\n${lines.join(",\n")}\n}\n`);
  console.log(name, Object.values(widths).map(({ height }) => height).join(" "));
}
socket.close();
child.kill();
child.on("exit", () => fs.rmSync(scratch, { recursive: true, force: true }));
