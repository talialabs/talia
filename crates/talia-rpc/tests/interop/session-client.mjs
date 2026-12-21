// Upstream's `RpcSession` (packages/client-runtime/src/rpc/session.ts), which
// the web UI connects with, against the session route of
// ../../examples/interop_server.rs: its frame-part joining, ack batching,
// byte-window acks, idle pings and schema decoding are upstream's, unmodified.
//
//   node --import ./register.mjs session-client.mjs --write-config <file>
//   node --import ./register.mjs session-client.mjs <port> <file>
//
// The session goes no further until it has decoded a `ServerConfig`, so the
// first form writes one for the server to send.
import * as NodeFs from "node:fs";

import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ServerConfig,
  WS_METHODS,
} from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as Socket from "effect/socket/Socket";

import { PrimaryConnectionTarget } from "upstream:packages/client-runtime/src/connection/model.ts";
import * as RpcSession from "upstream:packages/client-runtime/src/rpc/session.ts";

// Kept in step with ../../examples/interop_server.rs.
const STREAM_LENGTH = 300;
const CONFIG_SNAPSHOTS = 40;
const LARGE_OUTPUT = "aé€😀".repeat(12_500);

const environment = {
  environmentId: EnvironmentId.make("environment-1"),
  label: "talia-rpc test server",
  platform: { os: "linux", arch: "x64" },
  serverVersion: "0.0.0-test",
  capabilities: { repositoryIdentity: true, connectionProbe: true },
};

// The config upstream's own session tests use.
const SERVER_CONFIG = {
  environment,
  auth: {
    policy: "loopback-browser",
    bootstrapMethods: ["one-time-token"],
    sessionMethods: ["browser-session-cookie", "bearer-access-token"],
    sessionCookieName: "t3_session",
  },
  cwd: "/tmp/workspace",
  keybindingsConfigPath: "/tmp/workspace/keybindings.json",
  keybindings: [],
  issues: [],
  providers: [],
  availableEditors: [],
  observability: {
    logsDirectoryPath: "/tmp/logs",
    localTracingEnabled: false,
    otlpTracesEnabled: false,
    otlpMetricsEnabled: false,
    otlpLogsEnabled: false,
  },
  settings: DEFAULT_SERVER_SETTINGS,
};

const [first, second] = process.argv.slice(2);
if (first === "--write-config") {
  NodeFs.writeFileSync(second, JSON.stringify(Schema.encodeSync(ServerConfig)(SERVER_CONFIG)));
  process.exit(0);
}
const port = first;

const TARGET = new PrimaryConnectionTarget({
  environmentId: environment.environmentId,
  label: environment.label,
  httpBaseUrl: `http://127.0.0.1:${port}`,
  wsBaseUrl: `ws://127.0.0.1:${port}`,
});

const check = (condition, message, detail) => {
  if (!condition) {
    throw new Error(`check failed: ${message}: ${JSON.stringify(detail)}`);
  }
};

/** Every envelope in the frames, parts joined and batches flattened. */
const envelopes = (frames) => {
  const whole = [];
  let pending = "";
  for (const frame of frames) {
    if (frame.startsWith("\u001e")) pending += frame.slice(1);
    else {
      whole.push(JSON.parse(pending + frame));
      pending = "";
    }
  }
  return whole.flat();
};

/**
 * Runs `body` with a connected session and a record of its socket's frames.
 * `ackWindow` is what the server is asked for and what it then advertises.
 */
const withSession = ({ ackWindow = 4, pingInterval = "1 hour" }, body) =>
  Effect.gen(function* () {
    const record = { url: null, sent: [], received: [] };
    // Only to record the frames and to try ack windows below upstream's 4.
    const constructor = Layer.succeed(Socket.WebSocketConstructor, (url) => {
      const rewritten = new URL(url);
      rewritten.searchParams.set("ackWindow", String(ackWindow));
      record.url = rewritten;
      const socket = new WebSocket(rewritten.toString(), {
        headers: { "x-ack-window": String(ackWindow) },
      });
      socket.addEventListener("message", (event) => record.received.push(event.data));
      const send = socket.send.bind(socket);
      socket.send = (data) => {
        record.sent.push(typeof data === "string" ? data : new TextDecoder().decode(data));
        send(data);
      };
      return socket;
    });
    const factory = yield* RpcSession.make({ pingInterval }).pipe(Effect.provide(constructor));
    const session = yield* factory.connect({
      environmentId: TARGET.environmentId,
      label: TARGET.label,
      httpBaseUrl: TARGET.httpBaseUrl,
      socketUrl: `ws://127.0.0.1:${port}/session/ws?orchestrationProtocol=2`,
      httpAuthorization: null,
      target: TARGET,
      descriptor: {
        ...environment,
        capabilities: { ...environment.capabilities, wsAckWindow: ackWindow },
      },
    });
    const config = yield* session.initialConfig;
    check(
      config.environment.capabilities.wsAckWindow === ackWindow,
      "the snapshot came through",
      config.environment.capabilities,
    );
    return yield* body(session, record);
  }).pipe(Effect.scoped);

/** The Acks and Interrupts the session sent for its request for `tag`. */
const requestOf = (record, tag, nth = 0) => {
  const sent = envelopes(record.sent);
  const request = sent.filter((message) => message._tag === "Request" && message.tag === tag)[nth];
  check(request !== undefined, `a request for ${tag} was sent`);
  const about = (message) => String(message.requestId) === String(request.id);
  return {
    acks: sent.filter((message) => message._tag === "Ack" && about(message)).length,
    interrupts: sent.filter((message) => message._tag === "Interrupt" && about(message)).length,
  };
};

const defectOf = (exit) => {
  check(Exit.isFailure(exit) && Cause.hasDies(exit.cause), "the failure is a defect", exit);
  return Cause.squash(exit.cause);
};

const calls = (ackWindow) =>
  withSession({ ackWindow }, (session, record) =>
    Effect.gen(function* () {
      const client = session.client;
      check(record.url.searchParams.get("frameParts") === "1", "frameParts", record.url.href);

      yield* session.probe;
      const probe = yield* client[WS_METHODS.serverProbe]({});
      check(probe.serverTime === "2026-01-02T03:04:05.000Z", "probe result", probe);

      const denied = yield* Effect.flip(client[WS_METHODS.serverGetConfig]({}));
      check(denied._tag === "EnvironmentAuthorizationError", "typed failure", denied);
      check(denied.requiredScope === "orchestration:operate", "typed failure scope", denied);

      const defect = defectOf(yield* Effect.exit(client[WS_METHODS.serverGetSettings]({})));
      check(defect.message === "the settings are on fire", "defect", String(defect));

      const unknown = defectOf(yield* Effect.exit(client[WS_METHODS.serverRefreshProviders]({})));
      check(unknown === "Unknown request tag: server.refreshProviders", "unknown", unknown);

      const numbers = yield* Stream.runCollect(
        client[WS_METHODS.pullRequestsSubscribeLinkedThreadRefreshes]({}),
      );
      check(numbers.length === STREAM_LENGTH, "stream length", numbers.length);
      check(numbers.every((value, index) => value === index), "stream order");

      // Upstream's count-windowed stream, to its end. `hostPressure` asks the
      // server for a run of snapshots.
      const snapshots = yield* Stream.runCollect(
        client[WS_METHODS.subscribeServerConfig]({ hostPressure: true }),
      );
      check(snapshots.length === CONFIG_SNAPSHOTS, "config snapshots", snapshots.length);

      // A stream the client stops reading.
      const taken = yield* client[WS_METHODS.subscribeHtmlPreviewTheme]({
        threadId: "thread-1",
        theme: { appearance: "dark", colors: {} },
      }).pipe(Stream.take(50), Stream.runCollect);
      check(taken.length === 50, "items taken", taken.length);
      yield* Effect.sleep("100 millis");
      const interrupted = requestOf(record, WS_METHODS.subscribeHtmlPreviewTheme);
      check(interrupted.interrupts === 1, "an Interrupt was sent", interrupted);

      // A byte-windowed stream with one event too large for one message.
      const events = yield* Stream.runCollect(
        client[WS_METHODS.terminalAttach]({ threadId: "thread-1", terminalId: "default" }),
      );
      check(events.length === 5, "terminal events", events.length);
      check(events[3].data === LARGE_OUTPUT, "large output", events[3].type);
      check(events[4].type === "closed", "last terminal event", events[4]);
      check(
        record.received.filter((frame) => frame.startsWith("\u001e")).length >= 2,
        "the large message came in parts",
      );
      check(
        record.received.every((frame) => Buffer.byteLength(frame) <= 48 * 1024),
        "no message is over 48 KiB",
      );

      yield* session.probe;
      return {
        ackWindow,
        numberAcks: requestOf(record, WS_METHODS.pullRequestsSubscribeLinkedThreadRefreshes).acks,
        configAcks: requestOf(record, WS_METHODS.subscribeServerConfig, 1).acks,
        terminalAcks: requestOf(record, WS_METHODS.terminalAttach).acks,
      };
    }),
  );

/** The client's own idle pings are answered. */
const pings = withSession({ pingInterval: "100 millis" }, (session, record) =>
  Effect.gen(function* () {
    const sentBefore = record.sent.length;
    yield* Effect.sleep("650 millis");
    const sent = record.sent.slice(sentBefore);
    check(sent.length >= 3, "the idle client pinged", sent);
    yield* session.probe;
    return { pings: sent.length };
  }),
);

const program = Effect.gen(function* () {
  const report = [];
  for (const ackWindow of [1, 2, 3, 4]) report.push(yield* calls(ackWindow));
  report.push(yield* pings);
  return report;
});

Effect.runPromise(program).then(
  (report) => {
    for (const entry of report) console.log(`  ${JSON.stringify(entry)}`);
    process.exit(0);
  },
  (error) => {
    console.error(error);
    process.exit(1);
  },
);
