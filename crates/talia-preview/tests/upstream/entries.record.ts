// What upstream's Playwright records, as its `ServerBrowser.ts` asks for it, of
// a page with a frame in a process of its own: console and network entries.
import { writeFileSync } from "node:fs";
import * as http from "node:http";
import * as path from "node:path";

const { chromium } = await import(
  `${process.env.TALIA_UPSTREAM}/node_modules/.pnpm/playwright-core@1.64.1/node_modules/playwright-core/index.mjs`
);

const pages: Record<string, string> = {
  "/":
    "<link rel=icon href=data:,>" +
    "<iframe src='http://b.localhost:{port}/apart'></iframe>",
  "/apart":
    "<link rel=icon href=data:,><script>" +
    "console.log('in the frame', 5); console.warn('careful');" +
    "const read = (answer) => answer.text();" +
    "fetch('/data').then(read).then(() => fetch('/missing')).then(read)" +
    "  .then(() => fetch('http://b.localhost:1/refused'))" +
    "  .catch(() => console.error('refused'));" +
    "setTimeout(() => { throw new Error('thrown in the frame') }, 0);</script>",
  "/data": "ok",
};

const server = http.createServer((request, response) => {
  const port = String((server.address() as { port: number }).port);
  const page = pages[request.url!];
  response.setHeader("origin-agent-cluster", request.url === "/apart" ? "?1" : "?0");
  response.setHeader("content-type", "text/html; charset=utf-8");
  response.statusCode = page === undefined ? 404 : 200;
  response.end(page?.replaceAll("{port}", port) ?? "");
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
const port = String((server.address() as { port: number }).port);
const shown = (text: string) => text.replaceAll(port, "PORT");

const browser = await chromium.launch();
const page = await browser.newPage();
const console_: string[] = [];
const network: string[] = [];
page.on("requestfailed", (request: any) => {
  network.push(`${request.method()} null ${shown(request.url())}`);
});
page.on("response", (response: any) => {
  network.push(`${response.request().method()} ${response.status()} ${shown(response.url())}`);
});
page.on("console", (message: any) => {
  const level = message.type() === "warning" ? "warn" : message.type();
  console_.push(`${level} ${message.text()}`);
});
await page.goto(`http://a.localhost:${port}/`);
await page.waitForTimeout(2000);
await browser.close();
server.closeAllConnections();
server.close();

writeFileSync(
  path.join(process.argv[2]!, "entries.json"),
  `${JSON.stringify({ pages, console: console_, network }, null, 2)}\n`,
);
