// Writes expected/app-control.json: where upstream's desktop app listens for `t3 app`, and what it
// answers, run from upstream's own code (`resolveDesktopAppControlAddress`,
// `startDesktopAppControlServer`, `DesktopAppActivationBroker`). Needs `. scripts/upstream-env.sh`,
// then `node app-control.mjs`. The app's parts that need a window are stood in for: none of them is
// reached by what runs here.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const STUBS = {
  "/DesktopEnvironment.ts": "export class DesktopEnvironment {}",
  "/DesktopObservability.ts":
    "export const makeComponentLogger = () => ({ logWarning: () => {} });",
  "/ElectronWindow.ts": "export class ElectronWindow {}",
  "/DesktopWindow.ts": "export class DesktopWindow {}",
  "/ipc/channels.ts": "export const DESKTOP_APP_ACTIVATION_REQUEST_CHANNEL = 'activation';",
};
registerHooks({
  resolve(specifier, context, next) {
    const stub = Object.entries(STUBS).find(([end]) => specifier.endsWith(end));
    if (!stub) return next(specifier, context);
    return { url: `data:text/javascript,${encodeURIComponent(stub[1])}`, shortCircuit: true };
  },
});

const from = (path) => import(`${process.env.TALIA_UPSTREAM}/${path}`);
const { startDesktopAppControlServer } = await from("apps/desktop/src/app/DesktopAppActivation.ts");
const { DesktopAppActivationBroker } = await from(
  "apps/desktop/src/app/DesktopAppActivationBroker.ts",
);
const { resolveDesktopAppControlAddress } = await from("packages/shared/src/desktopAppControl.ts");

const addresses = [];
for (const platform of ["linux", "darwin"]) {
  for (const stateDir of ["/home/someone/.t3/userdata", "/srv/a b/ü/dev"]) {
    for (const tempDir of ["/tmp", "/var/folders/xy/T", `/t/${"a".repeat(62)}`, `/t/${"b".repeat(67)}`]) {
      const input = { stateDir, platform, tempDir, userId: 1000, joinPath: join };
      const { address, directory } = resolveDesktopAppControlAddress(input);
      addresses.push({ platform, stateDir, tempDir, userId: 1000, address, directory });
    }
  }
}

const request = (changes = {}) =>
  JSON.stringify({
    version: 1,
    requestId: "r-1",
    type: "open-workspace",
    workspaceRoot: "/srv/tower",
    platform: "linux",
    ...changes,
  });
const line = (text) => `${text}\n`;

const CASES = {
  plain: line(request()),
  mac: line(request({ platform: "darwin" })),
  windows: line(request({ platform: "win32" })),
  extra: line(request({ run: "now" })),
  spaced: line(`  ${request()}  `),
  crlf: `${request()}\r\n`,
  second: line(request()) + line(request({ requestId: "r-2" })),
  "not-json": line("open /srv"),
  empty: line(""),
  array: line("[]"),
  null: line("null"),
  number: line("1"),
  version: line(request({ version: 2 })),
  "version-text": line(request({ version: "1" })),
  type: line(request({ type: "close" })),
  platform: line(request({ platform: "aix" })),
  "no-id": line(request({ requestId: undefined })),
  "blank-id": line(request({ requestId: "  " })),
  "number-id": line(request({ requestId: 7 })),
  "spaced-id": line(request({ requestId: " r-1 ", type: "close" })),
  "padded-id": line(request({ requestId: " r-1 " })),
  "no-root": line(request({ workspaceRoot: undefined })),
  "blank-root": line(request({ workspaceRoot: " \u00a0 " })),
  "padded-root": line(request({ workspaceRoot: " /srv/tower " })),
  "too-large": "a".repeat(64 * 1024 + 1),
  "too-large-line": line(request({ run: "a".repeat(64 * 1024) })),
};

const ask = (address, bytes) =>
  new Promise((resolve) => {
    const socket = connect(address);
    let reply = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => (reply += chunk));
    socket.on("error", () => {});
    socket.on("close", () => resolve(reply));
    socket.write(bytes);
  });

const temp = mkdtempSync(join(tmpdir(), "talia-control-"));
const directory = join(temp, "d");
const address = join(directory, "a.sock");
let received = null;
const server = await startDesktopAppControlServer({
  platform: "linux",
  address,
  directory,
  userId: process.getuid(),
  handle: async (asked) => {
    received = asked;
    return {
      version: 1,
      requestId: asked.requestId,
      ok: true,
      projectId: "project-1",
      threadId: "thread-1",
    };
  },
  cancel: () => {},
  onReclaimError: (error) => {
    throw error;
  },
});
const lines = [];
for (const [name, send] of Object.entries(CASES)) {
  received = null;
  const reply = await ask(address, send);
  lines.push({ name, send, reply, received });
}
await server.close();
rmSync(temp, { recursive: true, force: true });

// The sentences of what ends a request that was taken.
const broker = () => new DesktopAppActivationBroker({ requestTimeoutMs: 20, activate: () => {} });
const asked = JSON.parse(request());
const ended = {};
const timing = broker();
const waiting = timing.request(asked);
ended.twice = await timing.request(asked);
ended.late = await waiting;
const cancelled = broker();
const left = cancelled.request(asked);
cancelled.cancel(asked.requestId);
ended.left = await left;
// The window goes after it was told of the request.
const clearing = broker();
clearing.registerRenderer(() => {});
const shown = clearing.request(asked);
clearing.clearRenderer();
ended.cleared = await shown;
const closing = broker();
const open = closing.request(asked);
closing.close();
ended.closing = await open;
ended.closed = await closing.request(asked);

const out = new URL("expected/", import.meta.url);
mkdirSync(out, { recursive: true });
writeFileSync(
  new URL("app-control.json", out),
  `${JSON.stringify({ addresses, lines, ended }, null, 1)}\n`,
);
