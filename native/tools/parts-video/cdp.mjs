// A headless Chromium spoken to over its DevTools socket, with a profile of its own that is
// deleted when it closes. Nothing but Node: no package.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

function browserPath() {
  if (process.env.PARTS_CHROME) return process.env.PARTS_CHROME;
  const cache = join(homedir(), ".cache", "ms-playwright");
  const found = (existsSync(cache) ? readdirSync(cache) : [])
    .filter((name) => name.startsWith("chromium_headless_shell-"))
    .sort((a, b) => Number(b.split("-")[1]) - Number(a.split("-")[1]));
  for (const name of found) {
    const path = join(cache, name, "chrome-headless-shell-linux64", "chrome-headless-shell");
    if (existsSync(path)) return path;
  }
  throw new Error("no headless Chromium found: set PARTS_CHROME to one");
}

export async function openBrowser() {
  const profile = mkdtempSync(join(tmpdir(), "parts-video-profile-"));
  const child = spawn(
    browserPath(),
    [
      "--headless",
      // As Playwright starts it; the page is made here and reaches nothing outside.
      "--no-sandbox",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "--hide-scrollbars",
      "--font-render-hinting=none",
      "--disable-background-networking",
      "--no-first-run",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  const url = await new Promise((resolve, reject) => {
    let said = "";
    const timer = setTimeout(() => reject(new Error(`no DevTools address: ${said}`)), 30_000);
    child.stderr.on("data", (chunk) => {
      said += chunk;
      const found = /DevTools listening on (ws:\S+)/.exec(said);
      if (found) {
        clearTimeout(timer);
        resolve(found[1]);
      }
    });
    child.on("exit", (code) => reject(new Error(`the browser ended (${code}): ${said}`)));
  });
  const socket = new WebSocket(url);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  const waiting = new Map();
  let last = 0;
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data);
    const answer = waiting.get(message.id);
    if (!answer) return;
    waiting.delete(message.id);
    if (message.error) answer.reject(new Error(message.error.message));
    else answer.resolve(message.result);
  };
  const send = (method, params = {}, sessionId) =>
    new Promise((resolve, reject) => {
      const id = ++last;
      waiting.set(id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params, sessionId }));
    });

  return {
    send,
    /** A page of `html`, `width` by `height` points at two pixels a point. */
    async page(html, width, height) {
      const { targetId } = await send("Target.createTarget", { url: "about:blank" });
      const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
      const call = (method, params) => send(method, params, sessionId);
      await call("Emulation.setDeviceMetricsOverride", {
        width,
        height,
        deviceScaleFactor: 2,
        mobile: false,
      });
      const evaluate = async (expression) => {
        const answer = await call("Runtime.evaluate", {
          expression,
          awaitPromise: true,
          returnByValue: true,
        });
        if (answer.exceptionDetails) {
          const detail = answer.exceptionDetails;
          throw new Error(detail.exception?.description ?? detail.text);
        }
        return answer.result.value;
      };
      const { frameTree } = await call("Page.getFrameTree");
      await call("Page.setDocumentContent", { frameId: frameTree.frame.id, html });
      await evaluate("window.ready ? window.ready : true");
      return {
        evaluate,
        /** Any other method of the protocol, for this page. */
        call,
        /** Of the whole page, or of its top left corner. */
        async picture(part) {
          const clip = part && { x: 0, y: 0, scale: 1, ...part };
          const { data } = await call("Page.captureScreenshot", { format: "png", clip });
          return Buffer.from(data, "base64");
        },
      };
    },
    async close() {
      socket.close();
      const gone = new Promise((resolve) => child.once("exit", resolve));
      child.kill();
      await gone;
      rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    },
  };
}
