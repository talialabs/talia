// Records what upstream does with the proxy variables, by
// running its own `outboundHttp.ts` under its Node against servers on this
// machine. `record.sh` runs it.
import { spawn } from "node:child_process";
import { createPrivateKey } from "node:crypto";
import * as fs from "node:fs";
import * as net from "node:net";
import * as tls from "node:tls";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const fixtures = path.join(here, "..", "fixtures");
const read = (name) => fs.readFileSync(path.join(fixtures, name));
const outbound = path.join(process.env.TALIA_UPSTREAM, "apps/server/src/outboundHttp.ts");

// What a proxy is asked: `PROXY` and `OTHER` speak HTTP or SOCKS in the clear,
// `TLSPROXY` speaks HTTP over TLS with a certificate of the made-up authority.
let asked = [];
const login = (head) => /^proxy-authorization: *(.*)$/im.exec(head)?.[1] ?? null;
function http(socket, secure) {
  let buffered = "";
  const onData = (chunk) => {
    buffered += chunk.toString("latin1");
    const end = buffered.indexOf("\r\n\r\n");
    if (end < 0) return;
    socket.off("data", onData);
    const head = buffered.slice(0, end);
    const [method, target] = head.split(" ");
    const how = method === "CONNECT" ? "connect" : "forward";
    asked.push({ how, to: target, secure, login: login(head), upgrade: /^upgrade:/im.test(head) });
    socket.end("HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
  };
  socket.on("data", onData);
}
function socks(socket) {
  let step = 0;
  let user = null;
  socket.on("data", (data) => {
    if (step === 0) {
      const withLogin = data.subarray(2, 2 + data[1]).includes(2);
      socket.write(Buffer.from([5, withLogin ? 2 : 0]));
      step = withLogin ? 1 : 2;
    } else if (step === 1) {
      const name = data.subarray(2, 2 + data[1]).toString();
      const at = 2 + data[1];
      user = `${name}:${data.subarray(at + 1, at + 1 + data[at]).toString()}`;
      socket.write(Buffer.from([1, 0]));
      step = 2;
    } else if (step === 2) {
      const type = data[3];
      let host;
      let at;
      if (type === 3) {
        host = data.subarray(5, 5 + data[4]).toString();
        at = 5 + data[4];
      } else if (type === 1) {
        host = [...data.subarray(4, 8)].join(".");
        at = 8;
      } else {
        host = `[${data.subarray(4, 20).toString("hex").match(/.{4}/g).join(":")}]`;
        at = 20;
      }
      asked.push({ how: "socks", to: `${host}:${data.readUInt16BE(at)}`, by: type === 3 ? "name" : "address", login: user });
      socket.end(Buffer.from([5, 1, 0, 1, 0, 0, 0, 0, 0, 0]));
      step = 3;
    }
  });
}
const secured = tls.createServer({ key: createPrivateKey({ key: read("leaf-key.der"), format: "der", type: "pkcs8" }).export({ format: "pem", type: "pkcs8" }), cert: read("leaf.pem") }, (socket) => {
  socket.on("error", () => {});
  which.push("TLSPROXY");
  http(socket, true);
});
secured.on("tlsClientError", () => {});
await new Promise((done) => secured.listen(0, "127.0.0.1", done));
function proxy() {
  const server = net.createServer((socket) => {
    socket.on("error", () => {});
    socket.once("data", (first) => {
      socket.pause();
      socket.unshift(first);
      if (first[0] === 0x05) socks(socket);
      else http(socket, false);
      socket.resume();
    });
  });
  return new Promise((done) => server.listen(0, "127.0.0.1", () => done(server)));
}
const one = await proxy();
const other = await proxy();
const PROXY = `127.0.0.1:${one.address().port}`;
const OTHER = `127.0.0.1:${other.address().port}`;
// By name: upstream refuses a proxy over TLS given by address (recorded below).
const TLSPROXY = `localhost:${secured.address().port}`;
let which = [];
one.on("connection", () => which.push("PROXY"));
other.on("connection", () => which.push("OTHER"));

const child = `
const m = await import(process.env.OUTBOUND);
m.keepOutboundFetchOnHttp1();
m.trustSystemCertificates();
const url = process.env.URL_ASKED;
const signal = AbortSignal.timeout(3000);
try {
  if (url.startsWith("ws")) {
    await new Promise((done) => { const socket = new WebSocket(url); socket.onopen = socket.onerror = done; signal.onabort = done; });
  } else await fetch(url, { signal });
  process.stdout.write("answered");
} catch (error) {
  process.stdout.write(String(error.cause?.code ?? error.cause?.message ?? error.name));
}
process.exit(0);
`;
function node(env, url) {
  return new Promise((done) => {
    const process_ = spawn(process.execPath, ["--input-type=module", "-e", child], {
      env: { PATH: process.env.PATH, OUTBOUND: outbound, URL_ASKED: url, ...env },
    });
    let out = "";
    let err = "";
    process_.stdout.on("data", (data) => (out += data));
    process_.stderr.on("data", (data) => (err += data));
    process_.on("close", (code) => done({ out, err, code }));
  });
}
const placed = (text) => text.replaceAll(PROXY, "PROXY").replaceAll(OTHER, "OTHER").replaceAll(TLSPROXY, "TLSPROXY");
async function decide(env, url) {
  asked = [];
  which = [];
  const real = Object.fromEntries(
    Object.entries(env).map(([name, value]) => [name, value.replace(/TLSPROXY/, TLSPROXY).replace(/(?<!TLS)PROXY(?!_)/, PROXY).replace(/OTHER/, OTHER)]),
  );
  const { out, err } = await node(real, url);
  if (err.includes("TypeError") || err.includes("InvalidArgumentError")) return { env, url, unusable: true };
  if (asked.length === 0) return { env, url, direct: true };
  const { how, to, secure, login: given, upgrade, by } = asked[0];
  const found = { env, url, proxy: which[0], how, to: placed(to) };
  if (secure) found.secure = true;
  if (given) found.login = given;
  if (upgrade) found.upgrade = true;
  if (by) found.by = by;
  return found;
}

const decisions = [];
const record = async (env, url) => decisions.push(await decide(env, url));
const on = { NODE_USE_ENV_PROXY: "1" };
const both = { ...on, HTTP_PROXY: "http://PROXY", HTTPS_PROXY: "http://PROXY" };
const plain = "http://a.test/x";
const tlsUrl = "https://a.test/x";

// When the variables count at all.
for (const value of [undefined, "0", "true", " 1", "1 ", "01", "1"]) {
  const env = { HTTP_PROXY: "http://PROXY" };
  if (value !== undefined) env.NODE_USE_ENV_PROXY = value;
  await record(env, plain);
}
await record({ NODE_OPTIONS: "--use-env-proxy", HTTP_PROXY: "http://PROXY" }, plain);
await record({ NODE_OPTIONS: "--max-old-space-size=200 --use-env-proxy", HTTP_PROXY: "http://PROXY" }, plain);
await record(on, plain);

// Which variable serves which address.
for (const env of [
  { HTTP_PROXY: "http://PROXY" },
  { HTTPS_PROXY: "http://PROXY" },
  { http_proxy: "http://PROXY" },
  { https_proxy: "http://PROXY" },
  { http_proxy: "http://OTHER", HTTP_PROXY: "http://PROXY" },
  { https_proxy: "http://OTHER", HTTPS_PROXY: "http://PROXY" },
  { http_proxy: "", HTTP_PROXY: "http://PROXY" },
  { https_proxy: "", HTTPS_PROXY: "http://PROXY", HTTP_PROXY: "http://OTHER" },
  { HTTP_PROXY: "http://PROXY", HTTPS_PROXY: "http://OTHER" },
  { ALL_PROXY: "http://PROXY" },
]) {
  for (const url of [plain, tlsUrl]) await record({ ...on, ...env }, url);
}

// NO_PROXY.
const addresses = [
  plain, tlsUrl, "http://sub.a.test/", "http://aa.test/", "http://A.Test/", "http://a.test./", "https://a.test:8443/",
  "http://a.test:80/", "http://[fd00::1]/", "https://[fd00::1]:8443/", "http://10.1.2.3/",
];
for (const list of [
  "", "a.test", ".a.test", "*.a.test", "*", " * ", "b.test,*", "*:80", "*:443", "a.test:443", "a.test:80", "a.test:8443",
  "a.test:0", "other.test,a.test", "other.test a.test", "other.test,, a.test", "A.TEST", "a.test.", "test", "*a.test",
  "a.test/", "http://a.test", "::1", "fd00::1", "[fd00::1]", "[fd00::1]:8443", "[fd00::1]:443", "10.1.2.3", "10.0.0.0/8",
  "10.1.2", ".test:443",
]) {
  for (const url of addresses) await record({ ...both, NO_PROXY: list }, url);
}
await record({ ...both, no_proxy: "", NO_PROXY: "a.test" }, plain);
await record({ ...both, no_proxy: "a.test", NO_PROXY: "b.test" }, plain);
await record({ ...both, no_proxy: "b.test", NO_PROXY: "a.test" }, plain);

// This machine and the tailnet.
for (const url of [
  "http://127.0.0.1:59999/", "https://127.0.0.1:59999/", "http://localhost:59999/", "http://[::1]:59999/",
  "https://node.tailnet.ts.net/.well-known/t3/environment",
]) await record(both, url);

// Proxies of other kinds, and logins.
for (const address of [
  "http://PROXY", "http://PROXY/", "http://PROXY/path", "http://PROXY?x=1", "http://PROXY#f", " http://PROXY ", "HTTP://PROXY", "https://TLSPROXY", "https://solo@TLSPROXY", "socks5://PROXY", "socks://PROXY", "socks5://PROXY/path", "socks5h://PROXY",
  "socks4://PROXY", "ftp://PROXY", "PROXY", "http://us%40r:p%3Aw@PROXY", "http://solo@PROXY", "http://:only@PROXY",
  "https://name:word@TLSPROXY", "socks5://name:word@PROXY", "socks5://solo@PROXY",
]) {
  const env = { ...on, HTTP_PROXY: address, HTTPS_PROXY: address, NODE_EXTRA_CA_CERTS: path.join(fixtures, "ca.pem") };
  for (const url of [plain, tlsUrl]) {
    const found = await decide({ ...env }, url);
    delete found.env.NODE_EXTRA_CA_CERTS;
    decisions.push(found);
  }
}
for (const url of ["http://[fd00::1]:81/", "http://10.1.2.3/"]) await record({ ...on, HTTP_PROXY: "socks5://PROXY" }, url);
// Without the authority the proxy over TLS is refused: nothing goes to it.
{
  const env = { ...on, HTTP_PROXY: "https://TLSPROXY" };
  const found = await decide(env, plain);
  decisions.push({ env, url: plain, refused: found.direct === true });
}
for (const url of [plain, tlsUrl]) {
  const env = { ...on, HTTP_PROXY: "https://127.0.0.1:" + secured.address().port, NODE_EXTRA_CA_CERTS: path.join(fixtures, "ca.pem") };
  asked = [];
  const { out } = await node(env, url);
  decisions.push({ env: { ...on, HTTP_PROXY: "https://127.0.0.1:1" }, url, refused: asked.length === 0, said: out });
}

// Sockets.
for (const url of ["ws://a.test/x", "wss://a.test/x"]) {
  await record(both, url);
  await record({ ...on, HTTP_PROXY: "socks5://PROXY" }, url);
}
await record({ ...both, NO_PROXY: "a.test" }, "ws://a.test/x");

one.close();
other.close();
secured.close();

const to = path.join(here, "expected.json");
fs.writeFileSync(to, `{\n"decisions": [\n${decisions.map((d) => JSON.stringify(d)).join(",\n")}\n]\n}\n`);
console.log(`${decisions.length} decisions`);
process.exit(0);
