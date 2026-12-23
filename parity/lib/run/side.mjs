// One scenario played against one server: the `t` a scenario file is written
// against, and the records it leaves to be compared.
import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";

import { addTunnel } from "./sandbox.mjs";
import { claudeLog, codexLog, stateRecords } from "./state.mjs";
import { openClient } from "./client.mjs";
import { freePort, startServer } from "./server.mjs";

export const MODEL = { instanceId: "claudeAgent", model: "claude-sonnet-4-6" };
const CODEX_MODEL = { instanceId: "codex", model: "gpt-parity" };

/** Upstream's words for a method it has not, and talia's for one nobody built. */
const NO_METHOD = /^Unknown request tag| is not available on this server yet$/;

/** `missing` when the server says it has no such method. */
const unknownMethod = (exit) =>
  exit?._tag === "Failure" &&
  exit.cause.some((reason) => reason._tag === "Die" && NO_METHOD.test(String(reason.defect)));

export async function runSide({ scenario, sandbox, command, upstream }) {
  const records = [];
  const commands = [];
  const labels = new Map();
  const startMs = Date.now();
  const port = await freePort();
  if (scenario.tunnel) addTunnel(sandbox, scenario.tunnel, port);
  const subscriptions = new Set();
  const listening = new Set();
  let server;
  let client;
  let cookie;
  let descriptor;

  const record = (label, kind, fields) => {
    const count = (labels.get(label) ?? 0) + 1;
    labels.set(label, count);
    const entry = { label: count === 1 ? label : `${label} (${count})`, kind, rows: [], ...fields };
    records.push(entry);
    return entry;
  };
  const start = async () => {
    server = await startServer({ command, upstream, sandbox, port });
  };

  const request = async ({ method = "GET", path, body, headers = {}, auth = true }) => {
    const response = await fetch(`${server.origin}${path}`, {
      method,
      redirect: "manual",
      signal: AbortSignal.timeout(30_000),
      headers: {
        ...(body === undefined ? {} : { "content-type": "application/json" }),
        ...(auth && cookie ? { cookie } : {}),
        ...headers,
      },
      ...(body === undefined ? {} : { body: typeof body === "string" ? body : JSON.stringify(body) }),
    });
    const raw = await response.text();
    // Whether the first heartbeat of a stream goes out before a short one ends is chance.
    const isStream = response.headers.get("content-type")?.startsWith("text/event-stream");
    const text = isStream ? raw.replaceAll(": ping\n\n", "") : raw;
    let parsed = text;
    try {
      parsed = JSON.parse(text);
    } catch {
      if (text.length > 2000) parsed = `<${text.length} characters of ${response.headers.get("content-type")}>`;
    }
    const answered = Object.fromEntries(response.headers);
    delete answered["set-cookie"];
    const cookies = response.headers.getSetCookie();
    return {
      status: response.status,
      headers: answered,
      cookies: cookies.map((line) => {
        const [pair, ...attributes] = line.split("; ");
        const [name, value] = pair.split("=");
        return { name, secret: value, attributes };
      }),
      body: parsed,
    };
  };

  const http = async (label, options) => {
    const { rows = [], ...rest } = options;
    const answer = await request(rest);
    record(label, "http", {
      value: answer,
      rows,
      request: { method: rest.method ?? "GET", path: rest.path },
    });
    return answer;
  };

  /**
   * Server-sent events, each parsed, until `close`. Recorded by the scenario, which knows what of
   * them matters.
   */
  const events = async ({ path, headers = {} }) => {
    const stop = new AbortController();
    const response = await fetch(`${server.origin}${path}`, { headers, signal: stop.signal });
    if (!response.ok) throw new Error(`${path} answered ${response.status}: ${await response.text()}`);
    const items = [];
    const wakes = new Set();
    let ended = false;
    const read = (async () => {
      let text = "";
      for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
        const parts = (text + chunk).split("\n\n");
        text = parts.pop();
        for (const part of parts) if (part.startsWith("data: ")) items.push(JSON.parse(part.slice(6)));
        for (const wake of wakes) wake();
      }
    })()
      .catch(() => {
        // Closed here, or by a server that stops: either way it has ended.
      })
      .finally(() => {
        ended = true;
        for (const wake of wakes) wake();
      });
    const stream = {
      items,
      headers: Object.fromEntries(response.headers),
      get ended() {
        return ended;
      },
      /** The first item for which `predicate` holds. */
      async waitFor(predicate, what = "the awaited event") {
        const deadline = Date.now() + 30_000;
        for (;;) {
          const found = items.find(predicate);
          if (found) return found;
          if (ended || Date.now() > deadline) throw new Error(`${what} never arrived`);
          await new Promise((resolve) => {
            const timer = setTimeout(done, 1000);
            function done() {
              clearTimeout(timer);
              wakes.delete(done);
              resolve();
            }
            wakes.add(done);
          });
        }
      },
      async close() {
        stop.abort();
        await read;
      },
    };
    listening.add(stream);
    return stream;
  };

  /** Signs in as the web app does; records the four answers if asked to. */
  const signIn = async ({ recorded = false } = {}) => {
    const step = recorded ? (label, options) => http(label, options) : (_, options) => request(options);
    const described = await step("environment descriptor", { path: "/.well-known/t3/environment", auth: false });
    descriptor = described.body;
    await step("session before sign-in", { path: "/api/auth/session", auth: false });
    const signedIn = await step("sign in", {
      method: "POST",
      path: "/api/auth/browser-session",
      body: { credential: server.token },
      auth: false,
    });
    const session = signedIn.cookies[0];
    if (!session) throw new Error(`sign-in set no cookie (status ${signedIn.status})`);
    cookie = `${session.name}=${session.secret}`;
    await step("session after sign-in", { path: "/api/auth/session" });
    return signedIn;
  };

  const connect = async (label = "connect") => {
    if (!cookie) await signIn();
    client = await openClient({ origin: server.origin, cookie, descriptor });
    // Providers are probed in the background after a start, so what a server
    // says about them depends on when it is asked. Ask once for a probe and
    // wait for it; a server without the method is found out by its scenarios.
    await client.call("server.refreshProviders", { omitProviders: true }).catch(() => {});
    record(label, "connect", { value: { connected: true }, rows: ["http:GET /ws"] });
    return client;
  };

  const answered = (tag, result) => ({
    rows: [`rpc:${tag}`],
    missing: unknownMethod(result.exit),
  });

  const call = async (label, tag, payload, options = {}) => {
    const result = await client.call(tag, payload, options);
    // As for a stream: a scenario may record what matters of the answer itself.
    if (options.recorded !== false) {
      record(label, "rpc", {
        value: { exit: result.exit ?? null, ...(result.clientError ? { clientError: result.clientError } : {}) },
        ...answered(tag, result),
        tag,
      });
    }
    const ok = result.exit?._tag === "Success" && !result.clientError;
    return { ok, value: ok ? result.exit.value : undefined, exit: result.exit };
  };

  /** A command through `tag`; its events are compared by its command id. */
  const command_ = async (tag, label, body) => {
    const answer = await call(label, tag, body);
    commands.push({ commandId: body.commandId, type: body.type, label });
    records.at(-1).rows.push(`command:${body.type}`);
    return answer;
  };

  const t = {
    project: sandbox.project,
    /** The sandbox's own HOME, where a scenario may put what an agent would. */
    home: sandbox.home,
    model: scenario.model ?? (scenario.codex ? CODEX_MODEL : MODEL),
    id: (name) => `parity-${name}`,
    now: () => new Date().toISOString(),
    get descriptor() {
      return descriptor;
    },
    /** The one-time credential this server printed when it started. */
    get pairingCredential() {
      return server.token;
    },
    signIn,
    connect,
    http,
    events,
    call,
    dispatch: (label, body) => command_("orchestration.dispatchCommand", label, body),
    mutateProject: (label, body) => command_("projects.mutate", label, body),

    /**
     * A stream to be recorded when closed, or only watched when the scenario
     * records what matters of it itself.
     */
    async subscribe(label, tag, payload, { recorded = true } = {}) {
      const stream = await client.subscribe(tag, payload);
      let closed = false;
      const subscription = {
        items: stream.items,
        /** Until `predicate(item)` holds for some item; `what` says what is awaited. */
        async waitFor(predicate, what = "the awaited item") {
          await stream.waitFor((items) => items.some(predicate));
          const found = stream.items.find(predicate);
          if (!found) throw new Error(`${label}: ${what} never arrived`);
          return found;
        },
        async close(options) {
          if (closed) return;
          closed = true;
          subscriptions.delete(subscription);
          const result = await stream.close(options);
          if (!recorded) return result;
          record(label, "stream", {
            value: {
              items: result.items,
              ...(result.exit ? { exit: result.exit } : {}),
              ...(result.clientError ? { clientError: result.clientError } : {}),
            },
            ...answered(tag, result),
            tag,
          });
          return result;
        },
      };
      subscriptions.add(subscription);
      return subscription;
    },

    /** A comparison point of the scenario's own. */
    record: (label, value, { rows = [], unordered = false } = {}) =>
      record(label, "value", { value, rows, unordered }),

    /**
     * Rows of the server's database, for what no call tells a client, such as a
     * hook's secret, or to wait for something no event announces.
     */
    database(query, ...params) {
      const db = new DatabaseSync(join(sandbox.base, "userdata", "statev2.sqlite"), { readOnly: true, timeout: 5000 });
      try {
        return db.prepare(query).all(...params);
      } finally {
        db.close();
      }
    },

    /** What the fake `claude` has been sent so far. */
    claudeLog: () => claudeLog(sandbox),
    codexLog: () => codexLog(sandbox),

    /**
     * For the one thing no event announces: that a server has finished what
     * the last step set off.
     */
    settle: (ms = 1000) => delay(ms),

    /** Lets the turn that asked to be held back (`PARITY WAIT`) begin. */
    releaseClaude: () => writeFileSync(`${sandbox.claudeLog}.go`, ""),
    releaseCodex: () => writeFileSync(`${sandbox.codexLog}.go`, ""),
    /** Lets the fake `agy` take the step it holds back. */
    releaseAgy: (step) => writeFileSync(`${sandbox.claudeLog}.${step}`, ""),
    /** Keeps the fake `agy` from reopening a session while `held`. */
    holdAgyResume: (held) => {
      const flag = `${sandbox.claudeLog}.hold-resume`;
      if (held) writeFileSync(flag, "");
      else rmSync(flag, { force: true });
    },
    /** How the login ends that a scripted `codex` waits for: `ok`, or what went wrong. */
    endCodexLogin: (outcome) => writeFileSync(`${sandbox.codexLog}.login`, outcome),

    /**
     * How a `claude` for a thread starts from now on: it `hangs` while it
     * connects to its MCP servers, or `connects` after a moment, which also
     * ends the hanging of one that does.
     */
    startClaude: (how) => writeFileSync(`${sandbox.claudeLog}.start`, how),

    /** Until the fake `claude` has logged a matching entry. */
    async claudeReceived(predicate, what = "a message to claude") {
      const deadline = Date.now() + 30_000;
      while (!claudeLog(sandbox).some(predicate)) {
        if (Date.now() > deadline) throw new Error(`${what} never reached claude`);
        await delay(25);
      }
    },

    /** Until the scripted `codex` has logged a matching entry. */
    async codexReceived(predicate, what = "a request to codex") {
      const deadline = Date.now() + 30_000;
      while (!codexLog(sandbox).some(predicate)) {
        if (Date.now() > deadline) throw new Error(`${what} never reached codex`);
        await delay(25);
      }
    },

    async disconnect() {
      for (const subscription of [...subscriptions]) await subscription.close();
      await client?.close();
      client = undefined;
    },

    /** Stops the server and starts it again on the same state. The sign-in stays. */
    async restart() {
      await t.disconnect();
      await server.stop();
      await start();
    },
  };

  let error;
  try {
    await start();
    await scenario.run(t);
  } catch (thrown) {
    error = thrown;
  } finally {
    await t.disconnect().catch(() => {});
    for (const stream of listening) await stream.close();
    await server?.stop();
  }
  const endMs = Date.now();
  if (server) {
    try {
      records.push(...stateRecords(sandbox, commands).map((entry) => ({ rows: [], ...entry })));
    } catch (thrown) {
      error ??= thrown;
    }
  }
  return { records, error, port, dir: sandbox.dir, startMs, endMs, head: sandbox.head };
}
