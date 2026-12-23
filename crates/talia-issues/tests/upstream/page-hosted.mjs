// GitCafe and TanStack Source for the browser step of their issues: a proxy that
// stands for both hosts, with a certificate authority of its own, and the
// `cafe` and `src` that hand out a token. One invented issue on each. Nothing
// is sent anywhere.

import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSecureServer } from "node:https";
import { join } from "node:path";

export const GITCAFE = {
  remote: "https://git.cafe/acme/app.git",
  row: "A draught under the door",
  body: "It whistles.",
  remark: "Hear it too.",
};

export const TANSTACK = {
  remote: "https://source.tanstack.com/@acme/app.git",
  row: "A crack in the pane",
  body: "It grows.",
  remark: "Saw it grow.",
  said: "A word for the pane",
};

const TOKEN = "walk-token";

/** `cafe` answers as a credential helper, `src` prints its token; both note their runs. */
function writeClis(bin, log) {
  const answers = { cafe: `protocol=https\nusername=octo\npassword=${TOKEN}\n`, src: `${TOKEN}\n` };
  for (const [name, said] of Object.entries(answers)) {
    const tool = join(bin, name);
    writeFileSync(
      tool,
      `#!${process.execPath}
const { appendFileSync, readFileSync } = require("node:fs");
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(log)}, ${JSON.stringify(name)} + " " + args.join(" ") + "\\n");
if (${JSON.stringify(name)} === "cafe") readFileSync(0, "utf8");
if (args.includes("token") || args.includes("credential")) process.stdout.write(${JSON.stringify(said)});
else process.exit(1);
`,
    );
    chmodSync(tool, 0o755);
  }
}

/** A certificate authority and a certificate of both hosts that it signed. */
function certificates(dir) {
  mkdirSync(dir, { recursive: true });
  const at = (name) => join(dir, name);
  const openssl = (...args) => execFileSync("openssl", args, { stdio: "ignore" });
  const key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
  openssl("req", "-x509", ...key, "-keyout", at("ca.key"), "-out", at("ca.pem"), "-days", "2",
    "-subj", "/CN=walk authority",
    "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign");
  openssl("req", ...key, "-keyout", at("leaf.key"), "-out", at("leaf.csr"), "-subj", "/CN=git.cafe");
  writeFileSync(at("leaf.ext"), "subjectAltName=DNS:git.cafe,DNS:source.tanstack.com\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n");
  openssl("x509", "-req", "-in", at("leaf.csr"), "-CA", at("ca.pem"), "-CAkey", at("ca.key"),
    "-CAcreateserial", "-days", "2", "-extfile", at("leaf.ext"), "-out", at("leaf.pem"));
  return { authority: at("ca.pem"), key: readFileSync(at("leaf.key")), cert: readFileSync(at("leaf.pem")) };
}

const ada = { kind: "local", actorId: "a-1", handle: "ada", displayName: "Ada Lee", avatarUrl: null };

const cafeIssue = {
  number: 7,
  title: GITCAFE.row,
  description: GITCAFE.body,
  stateType: "started",
  author: ada,
  createdAt: "2026-03-01T01:00:00.000Z",
  updatedAt: "2026-03-02T10:00:00.000Z",
  closedAt: null,
  labels: [{ name: "bug", color: "d73a4a" }],
  assignees: [],
};

function cafe(path) {
  if (path === "/api/auth/principal") return { actorId: "a-1", handle: "octo" };
  if (path === "/api/repos/acme/app/issues/") return { items: [cafeIssue], next: null };
  if (path === "/api/repos/acme/app/issues/7") return cafeIssue;
  if (path === "/api/repos/acme/app/issues/7/comments/")
    return { items: [{ id: "c-1", author: ada, body: GITCAFE.remark, createdAt: "2026-03-02T10:00:00.000Z" }], next: null };
  if (path === "/api/repos/acme/app/labels") return { items: [{ id: "L1", name: "bug", color: "d73a4a" }], next: null };
  return undefined;
}

const day = (number) => Date.UTC(2026, 2, number, 12);

/** TanStack Source, which keeps what is written to it. */
function tanstack() {
  let state = "open";
  const comments = [{ id: 101, comment: TANSTACK.remark, author: "bob", at: day(2) }];
  const row = () => ({
    number: 9,
    title: TANSTACK.row,
    state,
    author: "ada",
    labels: ["bug"],
    assignees: [],
    comments: comments.length,
    createdAt: day(1),
  });
  return (method, url, body) => {
    const path = url.pathname;
    if (path === "/api/v1/user") return { username: "octo" };
    if (path === "/api/v1/repos/acme/app/labels") return [{ name: "bug", color: "d73a4a" }];
    if (path === "/api/v1/repos/acme/app/issues" && method === "GET")
      return { items: url.searchParams.get("state") === state ? [row()] : [], next: null };
    if (path === "/api/v1/repos/acme/app/issues/9" && method === "GET")
      return { ...row(), kind: "issue", body: TANSTACK.body, timeline: comments, next: null, fixedBy: [] };
    if (path === "/api/v1/repos/acme/app/issues/9" && method === "PATCH") {
      state = body.state ?? state;
      return {};
    }
    if (path === "/api/v1/repos/acme/app/issues/9/comments" && method === "POST") {
      comments.push({ id: 100 + comments.length + 1, comment: body.body, author: "octo", at: day(3) });
      return {};
    }
    return undefined;
  };
}

/**
 * Puts `cafe` and `src` into `bin` and starts the proxy. `env` sends a server
 * that is started with it there; `asked` is each request as `METHOD host path`
 * and `runs` each run of the two CLIs.
 */
export async function serveHosted(dir, bin) {
  const log = join(dir, "hosted-clis.log");
  writeClis(bin, log);
  const { authority, key, cert } = certificates(join(dir, "hosted-tls"));
  const asked = [];
  const source = tanstack();
  const hosts = createSecureServer({ key, cert }, (request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const host = request.headers.host;
      const url = new URL(request.url, `https://${host}`);
      asked.push(`${request.method} ${host} ${url.pathname}`);
      const text = Buffer.concat(chunks).toString("utf8");
      const body = text === "" ? undefined : JSON.parse(text);
      const answer =
        request.headers.authorization !== `Bearer ${TOKEN}`
          ? undefined
          : host === "git.cafe"
            ? cafe(url.pathname)
            : source(request.method, url, body);
      response.writeHead(answer === undefined ? 404 : 200, { "content-type": "application/json" });
      response.end(JSON.stringify(answer ?? { error: "No such thing.", detail: "No such thing." }));
    });
  });
  const proxy = createServer((_, response) => response.writeHead(502).end());
  const open = new Set();
  proxy.on("connect", (request, socket, head) => {
    open.add(socket);
    socket.on("error", () => {});
    socket.on("close", () => open.delete(socket));
    if (!["git.cafe:443", "source.tanstack.com:443"].includes(request.url)) {
      socket.end("HTTP/1.1 502 Bad Gateway\r\n\r\n");
      return;
    }
    socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    if (head.length > 0) socket.unshift(head);
    hosts.emit("connection", socket);
  });
  await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  const address = `http://127.0.0.1:${proxy.address().port}`;
  const local = "127.0.0.1,localhost";
  return {
    env: {
      NODE_USE_ENV_PROXY: "1",
      HTTP_PROXY: address,
      HTTPS_PROXY: address,
      NO_PROXY: local,
      // The lower-case names come first.
      http_proxy: address,
      https_proxy: address,
      no_proxy: local,
      SSL_CERT_FILE: authority,
    },
    asked,
    runs: () => (existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean) : []),
    close: () => {
      for (const socket of open) socket.destroy();
      proxy.close();
    },
  };
}
