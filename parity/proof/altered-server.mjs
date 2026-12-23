// A target that is upstream with one thing changed on the wire, to show that
// the runner catches it:
//
//   parity/run 06-threads --against \
//     "node <this file> {upstream} {port} {base_dir} {project} 'Renamed thread=>Renamed threat'"
//
// It starts upstream on another port and passes everything through, replacing
// the one text in HTTP bodies and in the frames the server sends. Upstream
// names its session cookie after its port, so that is translated both ways.
import { spawn } from "node:child_process";
import { readdirSync } from "node:fs";
import { createServer, request } from "node:http";
import { createRequire } from "node:module";
import { createServer as createSocket } from "node:net";
import { setTimeout as delay } from "node:timers/promises";
import { brotliCompressSync, brotliDecompressSync, gunzipSync, gzipSync, zstdCompressSync, zstdDecompressSync } from "node:zlib";

const [upstream, port, baseDir, project, change] = process.argv.slice(2);
const [from, to] = change?.split("=>") ?? [];
if (!from || to === undefined) {
  console.error("usage: altered-server.mjs <upstream> <port> <base_dir> <project> '<from>=><to>'");
  process.exit(2);
}
const pnpm = `${upstream}/node_modules/.pnpm`;
const wsDir = readdirSync(pnpm).find((name) => name.startsWith("ws@8."));
const { WebSocket, WebSocketServer } = createRequire(`${pnpm}/${wsDir}/node_modules/ws/package.json`)("ws");

const inner = await new Promise((resolve) => {
  const server = createSocket().listen(0, "127.0.0.1", () => {
    const { port: free } = server.address();
    server.close(() => resolve(free));
  });
});
const child = spawn(
  process.execPath,
  [`${upstream}/apps/server/src/bin.ts`, "serve", "--port", String(inner), "--host", "127.0.0.1", "--base-dir", baseDir, project],
  // Upstream's server: without the runtime directory it makes no units in the machine's systemd.
  { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, XDG_RUNTIME_DIR: undefined } },
);
child.on("exit", (code) => process.exit(code ?? 0));

// Larger bodies come compressed; they are opened and closed again the same way.
const CODECS = {
  gzip: [gunzipSync, gzipSync],
  br: [brotliDecompressSync, brotliCompressSync],
  zstd: [zstdDecompressSync, zstdCompressSync],
};

const outwards = (text) => text.replaceAll(`t3_session_${inner}_`, `t3_session_${port}_`);
const inwards = (text) => text.replaceAll(`t3_session_${port}_`, `t3_session_${inner}_`);
const headersIn = (headers) => ({ ...headers, ...(headers.cookie ? { cookie: inwards(headers.cookie) } : {}) });

const proxy = createServer((incoming, outgoing) => {
  const forwarded = request(
    { host: "127.0.0.1", port: inner, method: incoming.method, path: incoming.url, headers: headersIn(incoming.headers) },
    (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const [open, close] = CODECS[response.headers["content-encoding"]] ?? [(raw) => raw, (raw) => raw];
        const raw = Buffer.concat(chunks);
        const text = raw.length > 0 ? open(raw).toString("latin1") : "";
        const body = text ? close(Buffer.from(outwards(text).replaceAll(from, to), "latin1")) : raw;
        const headers = { ...response.headers };
        if (headers["set-cookie"]) headers["set-cookie"] = headers["set-cookie"].map(outwards);
        if (headers["content-length"] !== undefined) headers["content-length"] = String(body.length);
        outgoing.writeHead(response.statusCode, headers);
        outgoing.end(body);
      });
    },
  );
  incoming.pipe(forwarded);
});

const sockets = new WebSocketServer({ noServer: true, perMessageDeflate: false });
proxy.on("upgrade", (incoming, socket, head) => {
  const target = new WebSocket(`ws://127.0.0.1:${inner}${incoming.url}`, {
    headers: { cookie: inwards(incoming.headers.cookie ?? "") },
    perMessageDeflate: false,
  });
  target.on("error", () => socket.destroy());
  target.on("open", () => {
    sockets.handleUpgrade(incoming, socket, head, (client) => {
      client.on("message", (data, binary) => target.send(data, { binary }));
      target.on("message", (data, binary) =>
        client.send(binary ? data : outwards(data.toString()).replaceAll(from, to), { binary }),
      );
      client.on("close", () => target.close());
      target.on("close", () => client.close());
    });
  });
});

// Say what upstream says (the pairing credential) only once both listen.
let output = "";
child.stdout.on("data", (chunk) => (output += chunk));
while (!(await fetch(`http://127.0.0.1:${inner}/.well-known/t3/environment`).catch(() => undefined))?.ok) await delay(50);
proxy.listen(Number(port), "127.0.0.1", () => {
  process.stdout.write(output);
  child.stdout.on("data", (chunk) => process.stdout.write(chunk));
});
