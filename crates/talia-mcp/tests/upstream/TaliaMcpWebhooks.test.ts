// talia: records what upstream's MCP endpoint does with webhooks. Not upstream code.
//
// The whole MCP layer is served over real HTTP with a milestone hub this file publishes into, and
// a receiver of this file's own on 127.0.0.1, the one host its `…ALLOWED_HOSTS` names. The clock
// stands at T0 until the file moves it; the requests and answers are real.
//
// Writes, under TALIA_DUMP_DIR:
//   wire/webhooks.json  the calls, what the receiver was told to answer and what it got, in order
import * as NodeHttp from "node:http";
import type * as NodeNet from "node:net";

import { NodeHttpServer } from "@effect/platform-node";
import { expect, it } from "@effect/vitest";
import { MilestoneEvent } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";
import { HttpBody, HttpClient, HttpRouter, HttpServer } from "effect/http";

import { SessionStore } from "../auth/SessionStore.ts";
import * as MilestoneHub from "../milestones/MilestoneHub.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import {
  type CallerName,
  layerOutsideClients,
  layerRegistry,
  tokenOf,
  toolHandlerServices,
} from "./TaliaMcpServices.ts";

process.env.T3CODE_MCP_WEBHOOK_ALLOWED_HOSTS = "127.0.0.1";

const T0 = Date.parse("2026-01-01T00:00:00.000Z");
const epoch = T0.toString(36);
const iso = (offset: number) => new Date(T0 + offset).toISOString();
const MINUTE = 60_000;

const secretOf = (byte: number, length = 32) =>
  `whsec_${Buffer.alloc(length, byte).toString("base64")}`;
const S1 = secretOf(1);
const S2 = secretOf(2);

const settled = (n: number, thread = "thread:parent") => ({
  id: `thread.run_settled:run:${n}`,
  occurredAt: iso(n),
  projectId: "project:one",
  threadId: thread,
  parentThreadId: null,
  actor: { type: "agent", id: "codex" },
  isSubagentChild: false,
  type: "thread.run_settled",
  runId: `run:${n}`,
  outcome: "completed",
});

type Reply =
  | "ok"
  | "wrong"
  | "text"
  | "huge"
  | "hang"
  | "hold"
  | { readonly status: number; readonly location?: string };

interface Got {
  readonly path: string;
  readonly headers: Record<string, string>;
  readonly body: string;
}

const makeReceiver = () => {
  const got: Array<Got> = [];
  const replies = new Map<string, Array<Reply>>();
  const held: Array<() => void> = [];
  const server = NodeHttp.createServer((request, response) => {
    const chunks: Array<Buffer> = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const path = request.url!;
      const body = Buffer.concat(chunks).toString("utf8");
      got.push({ path, headers: request.headers as Record<string, string>, body });
      let parsed: any;
      try {
        parsed = JSON.parse(body);
      } catch {
        parsed = {};
      }
      const answer = (reply: Reply) => {
        const echo = (extra: Record<string, unknown> = {}) =>
          parsed.type === "verification"
            ? JSON.stringify({ challenge: parsed.challenge, ...extra })
            : "";
        if (typeof reply === "object") {
          response.writeHead(reply.status, reply.location ? { location: reply.location } : {});
          response.end(echo());
        } else if (reply === "ok") {
          response.writeHead(200);
          response.end(echo());
        } else if (reply === "wrong") {
          response.writeHead(200);
          response.end(JSON.stringify({ challenge: "not it" }));
        } else if (reply === "text") {
          response.writeHead(200);
          response.end("thanks");
        } else if (reply === "huge") {
          response.writeHead(200);
          response.end(echo({ padding: "x".repeat(9000) }));
        }
      };
      const reply = replies.get(path)?.shift() ?? "ok";
      if (reply === "hang") return;
      if (reply === "hold") held.push(() => answer("ok"));
      else answer(reply);
    });
  });
  return { got, replies, held, server };
};

const clientInfo = { name: "talia-recorder", version: "1.0.0" };
const meta = {
  "io.modelcontextprotocol/protocolVersion": "2026-07-28",
  "io.modelcontextprotocol/clientCapabilities": {},
  "io.modelcontextprotocol/clientInfo": clientInfo,
};

const real = (ms: number) => Effect.promise(() => new Promise((resolve) => setTimeout(resolve, ms)));

it.effect("talia: MCP webhooks", () =>
  Effect.scoped(
    Effect.gen(function* () {
      yield* TestClock.setTime(T0);
      const receiver = makeReceiver();
      yield* Effect.acquireRelease(
        Effect.promise(
          () => new Promise<void>((resolve) => receiver.server.listen(0, "127.0.0.1", resolve)),
        ),
        () =>
          Effect.sync(() => {
            receiver.server.closeAllConnections();
            receiver.server.close();
          }),
      );
      const port = (receiver.server.address() as NodeNet.AddressInfo).port;
      // A port nothing listens on.
      const closed = yield* Effect.promise(
        () =>
          new Promise<number>((resolve) => {
            const spare = NodeHttp.createServer();
            spare.listen(0, "127.0.0.1", () => {
              const free = (spare.address() as NodeNet.AddressInfo).port;
              spare.close(() => resolve(free));
            });
          }),
      );
      const at = (path: string) => `http://127.0.0.1:${port}${path}`;

      const hubContext = yield* Layer.build(MilestoneHub.layer);
      const hub = Context.get(hubContext, MilestoneHub.MilestoneHub);
      const handlers = yield* Layer.build(toolHandlerServices);
      const settings = Context.get(
        handlers as Context.Context<ServerSettings.ServerSettingsService>,
        ServerSettings.ServerSettingsService,
      );
      const revoked = yield* Deferred.make<void>();
      const server = McpHttpServer.layer.pipe(
        Layer.provide(layerRegistry),
        Layer.provide(layerOutsideClients),
        Layer.provide(Layer.succeedContext(hubContext)),
        Layer.provide(
          Layer.mock(SessionStore)({ awaitInvalidation: () => Deferred.await(revoked) }),
        ),
        Layer.provide(Layer.succeedContext(handlers)),
      );
      yield* HttpRouter.serve(server, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);
      const http = yield* HttpClient.HttpClient;

      const steps: Array<any> = [];
      let id = 0;
      // Also after a failure, to see how far it came.
      yield* Effect.addFinalizer(() =>
        Effect.sync(() =>
          writeJson("wire/webhooks.json", { ...header(), startedAt: iso(0), port, closed, steps }),
        ),
      );

      const start = Effect.fn("talia.start")(function* (
        label: string,
        method: string,
        params: Record<string, unknown>,
        caller: CallerName,
      ) {
        const body = {
          jsonrpc: "2.0",
          id: (id += 1),
          method,
          params: { ...params, _meta: meta },
        };
        const headers: Record<string, string> = {
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${tokenOf(caller)}`,
          "mcp-method": method,
          "mcp-protocol-version": "2026-07-28",
          ...(typeof params.name === "string" ? { "mcp-name": params.name } : {}),
        };
        steps.push({ op: "start", label, request: { headers, body } });
        return yield* Effect.forkChild(
          Effect.gen(function* () {
            const response = yield* http.post("/mcp", {
              headers,
              body: HttpBody.text(JSON.stringify(body), "application/json"),
            });
            const text = yield* response.text;
            return {
              status: response.status,
              body: parseBody(response.headers["content-type"], text).value as any,
            };
          }),
        );
      });
      const finish = Effect.fn("talia.finish")(function* (
        label: string,
        fiber: Fiber.Fiber<{ status: number; body: any }, unknown>,
      ) {
        const response = yield* Fiber.join(fiber);
        steps.push({ op: "finish", label, response });
        return response.body;
      });
      const call = Effect.fn("talia.call")(function* (
        label: string,
        method: string,
        params: Record<string, unknown>,
        caller: CallerName = "outside-client",
      ) {
        const fiber = yield* start(label, method, params, caller);
        return yield* finish(label, fiber);
      });

      /** Waits for `count` more requests at the receiver, and a moment for any more than that. */
      let taken = 0;
      const received = (count: number) =>
        Effect.gen(function* () {
          for (let waited = 0; receiver.got.length < taken + count; waited += 20) {
            if (waited > 5000) {
              throw new Error(
                `after step ${steps.length}: ${receiver.got.length - taken} of ${count} requests`,
              );
            }
            yield* real(20);
          }
          yield* real(150);
          const requests = receiver.got.slice(taken);
          taken = receiver.got.length;
          steps.push({ op: "received", requests });
          return requests;
        });
      /** Everything that comes until the receiver has been quiet for a while. */
      const drained = Effect.gen(function* () {
        for (let seen = -1; seen !== receiver.got.length; ) {
          seen = receiver.got.length;
          yield* real(300);
        }
        const requests = receiver.got.slice(taken);
        taken = receiver.got.length;
        steps.push({ op: "received", requests });
        return requests;
      });
      const reply = (path: string, ...replies: Array<Reply>) => {
        receiver.replies.set(path, [...replies]);
        steps.push({ op: "reply", path, replies });
      };
      const release = () => {
        steps.push({ op: "release" });
        for (const answer of receiver.held.splice(0)) answer();
      };
      const advance = Effect.fn("talia.advance")(function* (ms: number) {
        steps.push({ op: "advance", ms });
        yield* TestClock.adjust(ms);
        yield* real(50);
      });
      const publish = Effect.fn("talia.publish")(function* (event: unknown) {
        const decoded = Schema.decodeUnknownSync(Schema.toCodecJson(MilestoneEvent))(event);
        steps.push({ op: "publish", event });
        yield* hub.publish(decoded);
      });
      const publishMany = Effect.fn("talia.publishMany")(function* (from: number, count: number) {
        steps.push({ op: "publishMany", from, count });
        for (let n = from; n < from + count; n += 1) {
          yield* hub.publish(
            Schema.decodeUnknownSync(Schema.toCodecJson(MilestoneEvent))(settled(n)),
          );
        }
      });

      const delivery = (path: string, secret: unknown = S1) => ({ url: at(path), secret });
      const subscribe = (
        label: string,
        path: string,
        rest: Record<string, unknown> = {},
        caller?: CallerName,
      ) =>
        call(
          label,
          "events/subscribe",
          { name: "thread.run_settled", cursor: null, delivery: delivery(path), ...rest },
          caller,
        );
      const unsubscribe = (label: string, path: string, rest: Record<string, unknown> = {}) =>
        call(label, "events/unsubscribe", {
          name: "thread.run_settled",
          delivery: { url: at(path) },
          ...rest,
        });
      /** A subscription of its own, its handshake done. */
      const subscribed = (label: string, path: string, rest: Record<string, unknown> = {}) =>
        Effect.gen(function* () {
          const fiber = yield* start(
            label,
            "events/subscribe",
            { name: "thread.run_settled", cursor: null, delivery: delivery(path), ...rest },
            "outside-client",
          );
          yield* received(1);
          return yield* finish(label, fiber);
        });
      const refresh = (label: string, path: string, rest: Record<string, unknown> = {}) =>
        subscribe(label, path, rest);

      // --- refusals that reach no endpoint -----------------------------------------------------

      const good = { url: "https://10.0.0.1/hook", secret: S1 };
      const refused = (label: string, params: Record<string, unknown>, caller?: CallerName) =>
        call(
          label,
          "events/subscribe",
          { name: "thread.run_settled", delivery: good, ...params },
          caller,
        );
      const url = (label: string, value: unknown) =>
        refused(label, { delivery: { url: value, secret: S1 } });
      const secret = (label: string, value: unknown) =>
        refused(label, { delivery: { url: "https://10.0.0.1/hook", secret: value } });

      yield* refused("no delivery", { delivery: undefined });
      yield* refused("delivery is text", { delivery: "x" });
      yield* refused("delivery is a list", { delivery: [] });
      yield* refused("delivery is empty", { delivery: {} });
      yield* url("url is a number", 5);
      yield* url("url is no url", "not a url");
      yield* url("url is plain http", "http://hooks.invalid/hook");
      yield* url("url is another scheme", "ftp://hooks.invalid/hook");
      yield* url("url has a user", "https://user@hooks.invalid/hook");
      yield* url("url has a password", "https://:pw@hooks.invalid/hook");
      yield* url("plain http with a user", `http://user@127.0.0.1:${port}/hook`);
      yield* secret("no secret", undefined);
      yield* secret("secret is a number", 5);
      yield* secret("secret without a prefix", Buffer.alloc(32, 1).toString("base64"));
      yield* secret("secret is no base64", "whsec_###");
      yield* secret("secret too short", secretOf(1, 23));
      yield* secret("secret too long", secretOf(1, 65));
      yield* secret("shortest secret", secretOf(1, 24));
      yield* secret("longest secret", secretOf(1, 64));
      yield* secret("secret without padding", secretOf(1).replace(/=+$/, ""));
      yield* secret("secret with a line break", `${secretOf(1).slice(0, 20)}\n${secretOf(1).slice(20)}`);
      yield* secret("secret of the url alphabet", `whsec_${Buffer.alloc(32, 255).toString("base64url")}`);
      yield* refused("mode push", { delivery: { mode: "push", ...good } });
      yield* refused("mode null", { delivery: { mode: null, ...good } });
      yield* refused("mode before url", { delivery: { mode: "poll" } });
      yield* refused("url before secret", { delivery: { url: "x" } });
      yield* refused("secret before address", { delivery: { url: "https://10.0.0.1/" } });
      yield* refused("ttlMs is negative", { ttlMs: -1 });
      yield* refused("ttlMs is a fraction", { ttlMs: 1.5 });
      yield* refused("ttlMs is text", { ttlMs: "1" });
      yield* refused("maxAgeMs is negative", { maxAgeMs: -1 });
      yield* refused("maxAgeMs is null", { maxAgeMs: null });
      yield* refused("cursor is a number", { cursor: 5 });
      yield* refused("arguments is a list", { arguments: [] });
      yield* refused("an unknown event", { name: "thread.nothing" });
      yield* refused("an unknown event and no delivery url", { name: "thread.nothing", delivery: {} });
      yield* refused("an agent of a thread", {}, "thread-claude");
      for (const address of [
        "https://10.0.0.1/hook",
        "https://127.0.0.2/hook",
        "https://127.1/hook",
        "https://0x7f000001/hook",
        "https://169.254.169.254/latest",
        "https://100.64.0.1/hook",
        "https://192.168.1.1/hook",
        "https://[::1]/hook",
        "https://[::ffff:127.0.0.1]/hook",
        "https://[fe80::1]/hook",
        "https://[fd00::1]/hook",
        "https://localhost/hook",
        "https://0.0.0.0/hook",
      ]) {
        yield* url(`address ${address}`, address);
      }
      yield* refused("wrong arguments at a refused address", { arguments: { projectIds: 5 } });
      yield* call("wrong arguments at an allowed one", "events/subscribe", {
        name: "thread.run_settled",
        arguments: { projectIds: 5 },
        delivery: delivery("/never"),
      });
      yield* call("events/unsubscribe without a url", "events/unsubscribe", {
        name: "thread.run_settled",
        delivery: {},
      });
      yield* call("events/unsubscribe without delivery", "events/unsubscribe", {
        name: "thread.run_settled",
      });
      yield* call("events/unsubscribe of a bad url", "events/unsubscribe", {
        name: "thread.run_settled",
        delivery: { url: "http://hooks.invalid/hook" },
      });
      yield* unsubscribe("events/unsubscribe of nothing", "/a");
      yield* call("events/unsubscribe of an unknown event", "events/unsubscribe", {
        name: "thread.nothing",
        delivery: { url: at("/a") },
      });
      yield* call(
        "events/unsubscribe by an agent",
        "events/unsubscribe",
        { name: "thread.run_settled", delivery: { url: at("/a") } },
        "thread-claude",
      );
      yield* received(0);

      // --- one subscription --------------------------------------------------------------------

      yield* subscribed("subscribe", "/a");
      yield* publish(settled(1));
      yield* received(1);
      yield* refresh("refresh after a delivery", "/a");
      yield* publish({ ...settled(2), id: "thread.input_resolved:x", type: "thread.input_resolved", requestId: "x", kind: "approval", resolution: "resolved", runId: undefined, outcome: undefined });
      yield* received(0);
      yield* refresh("refresh after another type", "/a", { cursor: "x.9" });
      yield* refresh("rotate the secret", "/a", { delivery: delivery("/a", S2) });
      yield* publish(settled(3));
      yield* received(1);
      yield* refresh("the same secret again", "/a", { delivery: delivery("/a", S2) });
      yield* advance(5 * MINUTE - 1);
      yield* publish(settled(4));
      yield* received(1);
      yield* advance(1);
      yield* publish(settled(5));
      yield* received(1);
      yield* refresh("ttl of one millisecond", "/a", { ttlMs: 1, delivery: delivery("/a", S2) });
      yield* refresh("ttl null", "/a", { ttlMs: null, delivery: delivery("/a", S2) });
      yield* refresh("ttl too long", "/a", { ttlMs: 1_000_000_000, delivery: delivery("/a", S2) });
      yield* refresh("ttl between", "/a", { ttlMs: 90_000, delivery: delivery("/a", S2) });
      yield* refresh("mode webhook and a fragment", "/a", {
        delivery: { mode: "webhook", url: at("/a#here"), secret: S2 },
      });
      yield* unsubscribe("unsubscribe", "/a", { delivery: { url: at("/a#there"), secret: "junk" } });
      yield* publish(settled(6));
      yield* received(0);
      yield* unsubscribe("unsubscribe again", "/a");

      // --- what makes two subscriptions, and replay -------------------------------------------

      yield* subscribe("replay", "/b", { cursor: `${epoch}.4` });
      yield* drained;
      yield* subscribe("another name of the same url", "/b", { name: "thread.needs_input" });
      yield* subscribe("with arguments", "/b", {
        arguments: { threadIds: ["thread:other"], includeSubagentChildren: false, z: 1 },
      });
      yield* subscribe("the same arguments in another order", "/b", {
        arguments: { z: 1, includeSubagentChildren: false, threadIds: ["thread:other"] },
      });
      yield* received(0);
      yield* unsubscribe("unsubscribe the one with arguments", "/b", {
        arguments: { z: 1, threadIds: ["thread:other"], includeSubagentChildren: false },
      });
      yield* unsubscribe("unsubscribe the replay", "/b");
      yield* subscribe("a cursor of another server", "/c", { cursor: "x.1" });
      yield* drained;
      yield* unsubscribe("unsubscribe it", "/c");

      // --- retries -----------------------------------------------------------------------------

      yield* advance(60 * MINUTE);
      yield* subscribed("subscribe for retries", "/r", { ttlMs: null });
      const failing = { status: 500 };
      reply("/r", failing, failing, failing, failing, failing);
      yield* publish(settled(7));
      yield* received(1);
      yield* refresh("after one failure", "/r", { ttlMs: null });
      yield* advance(29_999);
      yield* received(0);
      yield* advance(1);
      yield* received(1);
      yield* advance(60_000);
      yield* received(1);
      yield* advance(120_000);
      yield* received(1);
      yield* publish(settled(8));
      yield* received(0);
      yield* advance(240_000);
      yield* received(2);
      yield* advance(600_000);
      yield* received(0);
      yield* refresh("after giving up and one more", "/r", { ttlMs: null });
      for (const [label, first] of [
        ["410", { status: 410 }],
        ["413", { status: 413 }],
      ] as const) {
        reply("/r", first);
        yield* publish(settled(label === "410" ? 9 : 10));
        yield* received(1);
        yield* advance(60_000);
        yield* received(0);
        yield* refresh(`after ${label}`, "/r", { ttlMs: null });
      }
      reply("/r", { status: 302, location: "/elsewhere" });
      yield* publish(settled(11));
      yield* received(1);
      yield* refresh("after a redirect", "/r", { ttlMs: null });
      yield* advance(30_000);
      yield* received(1);
      reply("/r", "hang");
      yield* publish(settled(12));
      yield* received(1);
      yield* advance(10_000);
      yield* refresh("after a timeout", "/r", { ttlMs: null });
      yield* advance(19_999);
      yield* received(0);
      yield* advance(1);
      yield* received(1);
      reply("/r", failing);
      yield* publish(settled(13));
      yield* received(1);
      yield* unsubscribe("unsubscribe while a retry waits", "/r");
      yield* advance(10 * MINUTE);
      yield* received(0);

      // --- expiry ------------------------------------------------------------------------------

      yield* subscribed("subscribe for a minute", "/e", { ttlMs: MINUTE });
      reply("/e", failing);
      yield* publish(settled(14));
      yield* received(1);
      yield* advance(29_000);
      yield* refresh("a refresh moves the end", "/e", { ttlMs: MINUTE });
      yield* advance(1_000);
      yield* received(1);
      yield* advance(58_999);
      yield* publish(settled(15));
      yield* received(1);
      yield* advance(1);
      yield* publish(settled(16));
      yield* received(0);
      yield* unsubscribe("unsubscribe an expired one", "/e");

      // --- verification ------------------------------------------------------------------------

      yield* advance(60 * MINUTE);
      const fails = (label: string, path: string, target?: string) =>
        Effect.gen(function* () {
          const fiber = yield* start(
            label,
            "events/subscribe",
            {
              name: "thread.run_settled",
              delivery: { url: target ?? at(path), secret: S1 },
            },
            "outside-client",
          );
          return { finish: () => finish(label, fiber) };
        });
      const failsAfter = (label: string, path: string, first: Reply) =>
        Effect.gen(function* () {
          reply(path, first);
          const pending = yield* fails(label, path);
          yield* received(1);
          yield* pending.finish();
        });
      yield* failsAfter("verification 500", "/v500", failing);
      yield* failsAfter("verification 404", "/v404", { status: 404 });
      yield* failsAfter("verification 410", "/v410", { status: 410 });
      yield* failsAfter("verification redirected", "/v302", { status: 302, location: "/elsewhere" });
      yield* failsAfter("verification wrong", "/vwrong", "wrong");
      yield* failsAfter("verification of text", "/vtext", "text");
      yield* failsAfter("verification too long", "/vhuge", "huge");
      {
        const pending = yield* fails("nothing listens", "", `http://127.0.0.1:${closed}/hook`);
        yield* pending.finish();
      }
      yield* advance(MINUTE);
      {
        const pending = yield* fails("TLS where there is none", "", `https://127.0.0.1:${port}/tls`);
        yield* pending.finish();
      }
      {
        reply("/vhang", "hang");
        const pending = yield* fails("verification hangs", "/vhang");
        yield* received(1);
        yield* advance(10_000);
        yield* pending.finish();
      }
      yield* call("a failure is remembered", "events/subscribe", {
        name: "thread.needs_input",
        delivery: { url: at("/v500"), secret: S2 },
      });
      yield* received(0);
      yield* advance(5 * MINUTE);
      {
        const pending = yield* fails("and forgotten after five minutes", "/v500");
        yield* received(1);
        yield* pending.finish();
      }
      yield* unsubscribe("unsubscribe the one that came through", "/v500");
      yield* advance(MINUTE);
      for (let n = 0; n < 10; n += 1) yield* failsAfter(`host ${n}`, `/h${n}`, failing);
      yield* call("one verification too many for a host", "events/subscribe", {
        name: "thread.run_settled",
        delivery: delivery("/h10"),
      });
      yield* call("a remembered failure at the limit", "events/subscribe", {
        name: "thread.run_settled",
        delivery: delivery("/h0"),
      });
      yield* received(0);
      yield* advance(MINUTE);
      yield* subscribed("a minute later", "/h10");
      yield* unsubscribe("unsubscribe after the limit", "/h10");

      // --- one handshake for two ---------------------------------------------------------------

      reply("/two", "hold");
      const both = { name: "thread.run_settled", cursor: null, delivery: delivery("/two") };
      const first = yield* start("first of two", "events/subscribe", both, "outside-client");
      yield* received(1);
      const second = yield* start("second of two", "events/subscribe", both, "outside-client");
      const third = yield* start(
        "another name, the same url",
        "events/subscribe",
        { ...both, name: "thread.needs_input" },
        "outside-client",
      );
      yield* real(300);
      release();
      yield* finish("first of two", first);
      yield* finish("second of two", second);
      yield* finish("another name, the same url", third);
      yield* received(0);
      yield* unsubscribe("unsubscribe of two", "/two");
      yield* unsubscribe("unsubscribe the other name", "/two", { name: "thread.needs_input" });

      // --- the cap -----------------------------------------------------------------------------

      yield* subscribed("cap 0", "/cap", { arguments: { threadIds: ["t0"] } });
      steps.push({ op: "fill", from: 1, to: 100 });
      for (let n = 1; n < 100; n += 1) {
        const fiber = yield* start(
          `cap ${n}`,
          "events/subscribe",
          {
            name: "thread.run_settled",
            cursor: null,
            delivery: delivery("/cap"),
            arguments: { threadIds: [`t${n}`] },
          },
          "outside-client",
        );
        const filled = yield* Fiber.join(fiber);
        if (filled.body.result === undefined) throw new Error(`cap ${n}: ${JSON.stringify(filled)}`);
        steps.pop();
      }
      yield* subscribe("the hundred and first", "/cap", { arguments: { threadIds: ["t100"] } });
      yield* subscribe("the hundred and first at a refused address", "/cap", {
        delivery: good,
      });
      yield* refresh("a refresh at the cap", "/cap", { arguments: { threadIds: ["t5"] } });
      yield* unsubscribe("unsubscribe at the cap", "/cap", { arguments: { threadIds: ["t5"] } });
      yield* subscribe("room again", "/cap", { arguments: { threadIds: ["t100"] } });
      yield* received(0);

      // --- gaps --------------------------------------------------------------------------------

      // Past the longest grant, so the hundred are gone.
      yield* advance(60 * MINUTE);
      yield* subscribed("subscribe for a gap", "/g", { ttlMs: null });
      reply("/g", "hold");
      yield* publish(settled(100));
      yield* received(1);
      yield* publishMany(101, 600);
      yield* real(300);
      // One event was already on its way when the rest came; the gap follows it.
      reply("/g", "ok", { status: 410 }, "hold");
      release();
      const afterGap = yield* received(3);
      const gap = JSON.parse(afterGap[1]!.body);
      expect(gap.type).toBe("gap");
      yield* refresh("after a gap it never took", "/g", { ttlMs: null, cursor: `${epoch}.1` });
      yield* refresh("still not past it", "/g", { ttlMs: null, cursor: `${epoch}.1` });
      yield* refresh("past it", "/g", { ttlMs: null, cursor: gap.cursor });
      yield* refresh("and after", "/g", { ttlMs: null, cursor: `${epoch}.1` });
      yield* unsubscribe("unsubscribe the gap", "/g");
      release();
      yield* real(200);
      // What was still on its way when it ended is of no interest.
      taken = receiver.got.length;

      // --- revocation --------------------------------------------------------------------------

      yield* advance(MINUTE);
      yield* subscribed("subscribe to be revoked", "/rev", { ttlMs: null });
      reply("/rev", failing);
      yield* publish(settled(1000));
      yield* received(1);
      steps.push({ op: "revoke" });
      yield* Deferred.succeed(revoked, undefined);
      yield* real(300);
      yield* received(0);
      yield* advance(30_000);
      yield* received(2);
      yield* unsubscribe("unsubscribe a revoked one", "/rev");
      yield* publish(settled(1001));
      yield* received(0);
    }),
  ).pipe(Effect.provide(NodeHttpServer.layerTest)),
  300_000,
);
