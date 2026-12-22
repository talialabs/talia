// Servers for the scenarios here: each on a throwaway home of its own
// (parity's sandbox), on a free port of this machine, and always stopped.
// Never point one at a server somebody uses.
import { createServer, request as httpRequest } from "node:http";
import path from "node:path";
import { gunzipSync } from "node:zlib";

import { createSandbox } from "../../../../parity/lib/run/sandbox.mjs";
import { freePort, startServer } from "../../../../parity/lib/run/server.mjs";
import { UPSTREAM } from "../../../../parity/lib/upstream.mjs";

// After `upstream.mjs`, which teaches Node where upstream's packages are.
const { openClient } = await import("../../../../parity/lib/run/client.mjs");

const root = path.resolve(import.meta.dirname, "../../../..");
/** What the scripted agent runs as. */
export const MODEL = { instanceId: "claudeAgent", model: "claude-sonnet-4-6" };
const LINES = {
  upstream:
    "exec node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}",
  talia: `exec ${process.env.TALIA_BINARY ?? path.join(root, "target/debug/talia")} serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`,
};

/** A server with its sandbox, a signed-in client and plain requests. */
export async function start(kind, dir, name, settings = {}, env = {}) {
  const sandbox = createSandbox(dir, name);
  Object.assign(sandbox.env, env);
  const { readFileSync, writeFileSync } = await import("node:fs");
  const file = path.join(sandbox.base, "userdata/settings.json");
  const before = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...before, environmentName: name, ...settings }));
  // The accepting side names the agent's client by what it sends of itself.
  const port = await freePort();
  const side = { kind, name, sandbox, port, origin: `http://127.0.0.1:${port}` };
  side.up = async () => {
    side.server = await startServer({ command: LINES[kind], upstream: UPSTREAM, sandbox, port });
    if (side.cookie === undefined) {
      const answer = await fetch(`${side.origin}/api/auth/browser-session`, {
        method: "POST",
        headers: { "content-type": "application/json", origin: side.origin },
        body: JSON.stringify({ credential: side.server.token }),
      });
      if (!answer.ok) throw new Error(`${name}: signing in gave ${answer.status}`);
      side.cookie = answer.headers.getSetCookie()[0].split(";")[0];
    }
    const described = await fetch(`${side.origin}/.well-known/t3/environment`);
    side.descriptor = await described.json();
    side.client = await openClient({ ...side, descriptor: side.descriptor });
  };
  side.down = async () => {
    await side.client?.close().catch(() => {});
    side.client = undefined;
    await side.server?.stop();
    side.server = undefined;
  };
  /** `anonymous`: without the cookie, which signing in would replace. */
  side.post = async (route, body, { anonymous = false } = {}) => {
    const answer = await fetch(side.origin + route, {
      method: "POST",
      headers: { "content-type": "application/json", origin: side.origin, ...(anonymous ? {} : { cookie: side.cookie }) },
      body: JSON.stringify(body),
    });
    const text = await answer.text();
    return { status: answer.status, body: text && JSON.parse(text) };
  };
  /** The value of a call, or the error the server sent. */
  side.call = async (method, payload) => {
    const { exit, clientError } = await side.client.call(method, payload, { timeoutMs: 60_000 });
    if (clientError) return { clientError };
    if (exit._tag === "Success") return exit.value ?? null;
    return { failed: exit.cause };
  };
  let made = 0;
  const id = (what) => `${name}-${what}-${(made += 1)}`;
  /** Until the turn of a message is over, with its checkpoint and what else follows. */
  const over = async (watch, messageId) => {
    const mine = ({ event }) => event?.type === "run.updated" && event.payload.userMessageId === messageId;
    const ends = (item) => mine(item) && /completed|failed|cancelled/.test(item.event.payload.status);
    await watch.waitFor((items) => items.some(ends), 60_000);
    if (!watch.items.some(ends)) throw new Error(`${name}: the turn of ${messageId} did not end`);
    await watch.close({ quietMs: 700 });
  };
  /** A thread of the scripted agent, once its first turn is over. */
  side.launch = async (text, more = {}) => {
    const projectId = (side.projectId ??= id("project"));
    if (made === 1) {
      const project = { type: "project.create", commandId: id("command"), projectId, title: "Project", workspaceRoot: sandbox.project };
      await side.call("projects.mutate", project);
    }
    const threadId = id("thread");
    const messageId = id("message");
    await side.call("orchestration.launchThread", {
      commandId: id("command"), creationSource: "web", threadId, projectId, title: "Say hello", modelSelection: MODEL,
      runtimeMode: "full-access", interactionMode: "default", workspaceStrategy: { type: "root" },
      initialMessage: { messageId, text, attachments: [] }, ...more,
    });
    const watch = await side.client.subscribe("orchestration.subscribeThread", { threadId, afterSequence: 0 });
    await over(watch, messageId);
    return threadId;
  };
  /** One more turn, until it is over. */
  side.say = async (threadId, text) => {
    const watch = await side.client.subscribe("orchestration.subscribeThread", { threadId });
    await watch.waitFor((items) => items.length > 0);
    const messageId = id("message");
    await side.call("orchestration.dispatchCommand", {
      type: "message.dispatch", commandId: id("command"), createdBy: "user", creationSource: "web", threadId,
      messageId, text, attachments: [], deliveryIntent: "auto", dispatchMode: { type: "start_immediately" },
    });
    await over(watch, messageId);
  };
  await side.up();
  return side;
}

/** `a` links to `b`. */
export async function linkTo(a, b, access) {
  const { body } = await b.post("/api/auth/pairing-token", { access, purpose: "peer-link" });
  return a.call("peerLinks.link", { url: b.origin, access, pairingCode: body.credential });
}

/**
 * Stands between two servers and writes down what goes through. The `Host` of
 * the caller is passed on, so the server behind it sees one address.
 */
export async function recorder(target) {
  const exchanges = [];
  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const body = Buffer.concat(chunks);
      const onward = httpRequest(
        { host: "127.0.0.1", port: target, method: request.method, path: request.url, headers: request.headers },
        (answer) => {
          const parts = [];
          response.writeHead(answer.statusCode, answer.headers);
          response.flushHeaders();
          const exchange = {
            method: request.method,
            path: request.url,
            headers: request.headers,
            body: body.toString(),
            status: answer.statusCode,
            answerHeaders: answer.headers,
            answer: "",
          };
          exchanges.push(exchange);
          answer.on("data", (chunk) => {
            parts.push(chunk);
            if (answer.headers["content-encoding"] !== "gzip") exchange.answer = Buffer.concat(parts).toString();
            response.write(chunk);
          });
          answer.on("end", () => {
            if (answer.headers["content-encoding"] === "gzip") exchange.answer = gunzipSync(Buffer.concat(parts)).toString();
            response.end();
          });
          answer.on("error", () => response.destroy());
        },
      );
      response.on("close", () => onward.destroy());
      onward.on("error", () => response.destroy());
      onward.end(body);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  return {
    port,
    origin: `http://127.0.0.1:${port}`,
    exchanges,
    close: () =>
      new Promise((resolve) => {
        server.closeAllConnections();
        server.close(resolve);
      }),
  };
}
