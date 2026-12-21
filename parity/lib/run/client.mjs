// One connection with upstream's own client code (the session the web app
// connects with), recording the frames as they are on the wire. The client
// decodes every answer with upstream's schemas; what is compared is the raw
// JSON the server sent.
import { ORCHESTRATION_V2_WS_METHODS, WsRpcGroup } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Socket from "effect/socket/Socket";
import * as Stream from "effect/Stream";

import { PrimaryConnectionTarget } from "upstream:packages/client-runtime/src/connection/model.ts";
import * as RpcSession from "upstream:packages/client-runtime/src/rpc/session.ts";

export { ORCHESTRATION_V2_WS_METHODS };

const PART_PREFIX = "\u001e";
const CONNECT_TIMEOUT_MS = 30_000;

const describe = (error) => String(error?.message ?? error?._tag ?? error);

const within = (promise, ms, what) => {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`timed out after ${ms / 1000}s: ${what}`)), ms);
    }),
  ]).finally(() => clearTimeout(timer));
};

/** The payload a method takes, from the JSON that would be on the wire. */
function decodePayload(tag, json) {
  const rpc = WsRpcGroup.requests.get(tag);
  if (!rpc) throw new Error(`upstream has no RPC method ${tag}`);
  return Schema.decodeUnknownSync(Schema.toCodecJson(rpc.payloadSchema))(json);
}

export async function openClient({ origin, cookie, descriptor }) {
  const requests = new Map(); // request id -> what was sent and received
  const waiting = []; // calls whose request has not been sent yet
  const activity = new Set(); // callbacks run on every frame received
  let socketOpens = 0;

  const received = (message) => {
    const request = requests.get(String(message.requestId));
    if (!request) return;
    if (message._tag === "Chunk") request.items.push(...message.values);
    if (message._tag === "Exit") request.exit = message.exit;
    request.changed = Date.now();
    for (const wake of activity) wake();
  };
  const sent = (message) => {
    if (message._tag !== "Request") return;
    const request = { tag: message.tag, payload: message.payload, items: [], exit: undefined, changed: Date.now() };
    requests.set(String(message.id), request);
    const index = waiting.findIndex((entry) => entry.tag === message.tag);
    if (index >= 0) waiting.splice(index, 1)[0].resolve(request);
  };
  const messages = (text) => [JSON.parse(text)].flat();

  const constructor = Layer.succeed(Socket.WebSocketConstructor, (url, protocols) => {
    socketOpens += 1;
    // A browser sends the cookie by itself; Node has to be told.
    const socket = new WebSocket(url, { protocols, headers: { cookie } });
    let parts = "";
    socket.addEventListener("message", (event) => {
      if (typeof event.data !== "string") return;
      if (event.data.startsWith(PART_PREFIX)) {
        parts += event.data.slice(1);
        return;
      }
      const whole = parts + event.data;
      parts = "";
      for (const message of messages(whole)) received(message);
    });
    const send = socket.send.bind(socket);
    socket.send = (data) => {
      if (typeof data === "string") for (const message of messages(data)) sent(message);
      send(data);
    };
    return socket;
  });

  const wsBaseUrl = origin.replace(/^http/, "ws");
  const target = new PrimaryConnectionTarget({
    environmentId: descriptor.environmentId,
    label: descriptor.label,
    httpBaseUrl: origin,
    wsBaseUrl,
  });
  const scope = Effect.runSync(Scope.make());
  const close = async () => {
    await within(Effect.runPromise(Scope.close(scope, Exit.void)), 10_000, "closing the session").catch(() => {});
  };

  const nextRequest = (tag) => new Promise((resolve) => waiting.push({ tag, resolve }));

  let session;
  try {
    session = await within(
      Effect.runPromise(
        Effect.gen(function* () {
          const factory = yield* RpcSession.make({ pingInterval: "1 hour" }).pipe(Effect.provide(constructor));
          return yield* factory.connect({
            environmentId: target.environmentId,
            label: target.label,
            httpBaseUrl: origin,
            socketUrl: `${wsBaseUrl}/ws?orchestrationProtocol=2`,
            httpAuthorization: null,
            target,
            descriptor,
          });
        }).pipe(Effect.provideService(Scope.Scope, scope)),
      ),
      CONNECT_TIMEOUT_MS,
      "opening the session",
    );
    await within(Effect.runPromise(session.initialConfig), CONNECT_TIMEOUT_MS, "the first config snapshot");
  } catch (error) {
    await close();
    throw new Error(`the client could not connect: ${describe(error)}`);
  }

  /** Waits until `done()` or, failing that, `ms`. Woken by every frame. */
  const waitFor = (done, ms) =>
    new Promise((resolve) => {
      if (done()) return resolve(true);
      const wake = () => done() && finish(true);
      const finish = (result) => {
        clearTimeout(timer);
        activity.delete(wake);
        resolve(result);
      };
      const timer = setTimeout(() => finish(false), ms);
      activity.add(wake);
    });

  const start = (tag, payload, effectOf) => {
    const decoded = decodePayload(tag, payload);
    const request = nextRequest(tag);
    const fiber = Effect.runFork(effectOf(session.client[tag](decoded)));
    return { request, fiber };
  };

  return {
    get socketOpens() {
      return socketOpens;
    },

    /** A unary call. Resolves with the wire exit and, if any, the client's own error. */
    async call(tag, payload, { timeoutMs = 30_000 } = {}) {
      const { request, fiber } = start(tag, payload, (effect) => effect);
      const sentRequest = await within(request, timeoutMs, `${tag} was not sent`);
      const exit = await within(Effect.runPromise(Fiber.await(fiber)), timeoutMs, `${tag} had no answer`).catch(
        (error) => error,
      );
      if (exit instanceof Error) {
        Effect.runFork(Fiber.interrupt(fiber));
        return { exit: sentRequest.exit, clientError: exit.message };
      }
      // The answer the server sent may still fail to decode in the client.
      const clientError =
        Exit.isFailure(exit) && sentRequest.exit?._tag !== "Failure" ? String(exit.cause) : undefined;
      return { exit: sentRequest.exit, clientError };
    },

    /** A stream, consumed as a UI would until it is closed. */
    async subscribe(tag, payload) {
      const { request, fiber } = start(tag, payload, (stream) => Stream.runDrain(stream));
      const sentRequest = await within(request, 30_000, `${tag} was not sent`);
      return {
        items: sentRequest.items,
        get exit() {
          return sentRequest.exit;
        },
        /** Until the predicate holds for the items so far, or the stream ends. */
        waitFor: (predicate, ms = 30_000) =>
          waitFor(() => sentRequest.exit !== undefined || predicate(sentRequest.items), ms),
        /** Waits for the stream to fall quiet, then interrupts it. */
        async close({ quietMs = 400, maxMs = 10_000 } = {}) {
          const deadline = Date.now() + maxMs;
          while (sentRequest.exit === undefined && Date.now() < deadline) {
            const idle = Date.now() - sentRequest.changed;
            if (idle >= quietMs) break;
            await waitFor(() => false, quietMs - idle);
          }
          const items = [...sentRequest.items];
          const exit = sentRequest.exit;
          const clientError = fiber.pollUnsafe?.();
          await within(Effect.runPromise(Fiber.interrupt(fiber)), 10_000, `interrupting ${tag}`).catch(() => {});
          return {
            items,
            exit,
            clientError:
              clientError && Exit.isFailure(clientError) && exit?._tag !== "Failure"
                ? String(clientError.cause)
                : undefined,
          };
        },
      };
    },

    close,
  };
}
