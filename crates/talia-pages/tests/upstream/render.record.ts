// What upstream's `headlessChrome.ts` makes of some pages: their heights, what
// is cut off and what the console says. `tests/it/main.rs` draws the same
// pages with talia. The pages hold boxes of fixed sizes, so that no font of the
// machine counts.
//
// Draws with the newest headless shell of Playwright's cache. crates/talia-preview/tests/upstream/record.sh
// runs it with the others.
import { readdirSync, writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "../../../talia-preview/tests/upstream/resolve.ts";

const cache = process.env.PLAYWRIGHT_BROWSERS_PATH!;
const prefix = "chromium_headless_shell-";
const newest = readdirSync(cache)
  .filter((name) => name.startsWith(prefix))
  .map((name) => Number(name.slice(prefix.length)))
  .sort((left, right) => left - right)
  .at(-1);
const platform = process.arch === "arm64" ? "linux" : "linux64";
const executable = path.join(cache, `${prefix}${newest}`, `chrome-headless-shell-${platform}`, "chrome-headless-shell");

const Effect = await import("effect/Effect");
const NodeServices = await import("@effect/platform-node/NodeServices");
const chrome = await load("apps/server/src/htmlRender/headlessChrome.ts");
const run = (effect) => Effect.runPromise(effect.pipe(Effect.provide(NodeServices.layer)));

const doc = (body) => `<!doctype html><style>html,body{margin:0}</style>${body}`;
const script = (body) => doc(`<div style="height:100px"></div><script>${body}</script>`);
const pages = [
  {
    name: "a box that reflows",
    html: doc("<style>div{height:120px}@media(max-width:500px){div{height:240px}}</style><div></div>"),
    width: 728,
  },
  { name: "taller than a picture", html: doc('<div style="height:9000px"></div>'), width: 300 },
  { name: "nothing at all", html: doc(""), width: 1600 },
  {
    name: "what the console says",
    html: script(
      `console.log("a", 1, true, null, undefined, {a: 1}, [2], -0, NaN, 12n, Symbol("s"));
       console.debug("d"); console.info("i"); console.warn("w"); console.error("e");
       console.assert(false, "asserted"); console.trace("t"); console.table([1]); console.dir("r");
       console.group("g"); console.count("c"); console.log("%s=%d", "n", 5);`,
    ),
    width: 400,
  },
  { name: "what goes wrong", html: script("throw new Error('boom')"), width: 400 },
  {
    name: "a long line and a long list",
    html: script(`console.log("x".repeat(600)); for (let n = 0; n < 30; n++) console.log("line " + n);`),
    width: 400,
  },
  {
    name: "what the page is told",
    html: script(
      `console.log(location.href, matchMedia("(prefers-color-scheme: light)").matches, innerWidth, innerHeight,
         devicePixelRatio, typeof RTCPeerConnection, isSecureContext, navigator.onLine);`,
    ),
    width: 520,
    appearance: "light",
    fragment: "#t3-theme=x",
  },
  {
    name: "what is not to be had",
    html: doc(
      '<div style="height:50px"></div><img style="display:block" src="file:///no/such.png" width="0" height="0"><img style="display:block" src="http://t3-page.localhost/other.png" width="0" height="0">',
    ),
    width: 400,
  },
];
const widths = [320, 500, 728];

const cases = [];
for (const page of pages) {
  const input = { executable, noSandbox: true, html: page.html };
  const appearance = page.appearance ?? "dark";
  const urlFragment = page.fragment ?? "";
  const { png, contentHeight, capturedHeight, consoleMessages } = await run(
    chrome.captureHtmlScreenshot({ ...input, width: page.width, appearance, urlFragment }),
  );
  const header = Buffer.from(png, "base64");
  const heights = await run(chrome.measureHtmlHeights({ ...input, widths, urlFragment }));
  cases.push({
    name: page.name,
    html: page.html,
    width: page.width,
    light: appearance === "light",
    fragment: urlFragment,
    picture: [header.readUInt32BE(16), header.readUInt32BE(20)],
    contentHeight,
    capturedHeight,
    consoleMessages,
    heights: [...heights].sort((left, right) => left[0] - right[0]),
  });
}

writeFileSync(path.join(process.argv[2]!, "render.json"), `${JSON.stringify({ widths, cases }, null, 1)}\n`);
