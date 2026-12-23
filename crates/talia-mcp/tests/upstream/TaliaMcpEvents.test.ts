// talia: records what upstream's MCP endpoint says about events. Not upstream code.
//
// The whole MCP layer is served over real HTTP with a milestone hub this file publishes into,
// and the clock stands at T0 until the file moves it.
//
// Writes, under TALIA_DUMP_DIR:
//   events.json        every event type as `events/list` describes it
//   wire/events.json   the milestones published and the exchanges, in order
import { NodeHttpServer } from "@effect/platform-node";
import { expect, it } from "@effect/vitest";
import { MilestoneEvent } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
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

const T0 = Date.parse("2026-01-01T00:00:00.000Z");
const iso = (offset: number) => new Date(T0 + offset).toISOString();
const epoch = T0.toString(36);
const encodeMilestone = Schema.encodeSync(Schema.toCodecJson(MilestoneEvent));

const threadEnvelope = (id: string, offset: number, thread: string, child = false) => ({
  id,
  occurredAt: iso(offset),
  projectId: thread === "thread:fork" ? "project:two" : "project:one",
  threadId: thread,
  parentThreadId: child ? "thread:parent" : null,
  actor: { type: "agent", id: "codex" },
  isSubagentChild: child,
});

const workflowEnvelope = (id: string, offset: number, run: string, parentRun: string | null) => ({
  id,
  occurredAt: iso(offset),
  projectId: null,
  threadId: null,
  parentThreadId: null,
  actor: { type: "system" },
  isSubagentChild: parentRun !== null,
  workflowRunId: run,
  workflow: parentRun === null ? "review" : "triage",
  runTitle: "review #7",
  parentWorkflowRunId: parentRun,
});

const settled = (n: number, thread = "thread:parent", child = false) => ({
  ...threadEnvelope(`thread.run_settled:run:${n}`, n, thread, child),
  type: "thread.run_settled",
  runId: `run:${n}`,
  outcome: "completed",
});

/** One of every type, with a subagent's thread, a second project and an invoked run. */
const published: ReadonlyArray<unknown> = [
  settled(1),
  settled(2, "thread:child", true),
  settled(3, "thread:fork"),
  {
    ...threadEnvelope("thread.needs_input:request:1", 4, "thread:parent"),
    actor: { type: "agent" },
    workflowRunId: "workflow-run:a",
    type: "thread.needs_input",
    requestId: "request:1",
    kind: "approval",
  },
  {
    ...threadEnvelope("thread.input_resolved:request:1", 5, "thread:parent"),
    actor: { type: "user" },
    type: "thread.input_resolved",
    requestId: "request:1",
    kind: "approval",
    resolution: "resolved",
  },
  {
    ...workflowEnvelope("workflow.run_started:workflow-run:a", 6, "workflow-run:a", null),
    type: "workflow.run_started",
  },
  {
    ...workflowEnvelope("workflow.needs_input:workflow-run:a:approve", 7, "workflow-run:a", null),
    type: "workflow.needs_input",
    step: "approve",
    question: "Ship it?",
  },
  {
    ...workflowEnvelope("workflow.input_resolved:workflow-run:a:approve", 8, "workflow-run:a", null),
    type: "workflow.input_resolved",
    step: "approve",
    resolution: "answered",
  },
  {
    ...workflowEnvelope("workflow.run_paused:workflow-run:a", 9, "workflow-run:a", null),
    type: "workflow.run_paused",
    reason: "A step failed.",
  },
  {
    ...workflowEnvelope("workflow.run_resumed:workflow-run:a", 10, "workflow-run:a", null),
    type: "workflow.run_resumed",
  },
  {
    ...workflowEnvelope("workflow.run_ended:workflow-run:a", 11, "workflow-run:a", null),
    type: "workflow.run_ended",
    outcome: "completed",
    detail: null,
  },
  {
    ...workflowEnvelope("workflow.run_started:workflow-run:b", 12, "workflow-run:b", "workflow-run:a"),
    type: "workflow.run_started",
  },
  {
    ...threadEnvelope("thread.guest_request:guest:one", 13, "thread:parent"),
    actor: { type: "guest", id: "share:one", label: "Sam" },
    type: "thread.guest_request",
    shareId: "share:one",
    guestMessageId: "guest:one",
  },
  {
    ...threadEnvelope("thread.guest_request_resolved:guest:one", 14, "thread:parent"),
    actor: { type: "user" },
    type: "thread.guest_request_resolved",
    shareId: "share:one",
    guestMessageId: "guest:one",
    resolution: "dismissed",
  },
  {
    ...threadEnvelope("pr.watch_wake:message:one", 15, "thread:fork"),
    actor: { type: "system", label: "pull request watch" },
    type: "pr.watch_wake",
    pullRequests: [
      { host: "github.com", repository: "me/app", number: 7 },
      { host: "github.com", repository: "me/app", number: 8 },
    ],
    outcome: "updated",
    summary: "#7, #8: new comments",
    watchEnded: false,
  },
];

const types = [
  "thread.run_settled",
  "thread.needs_input",
  "thread.input_resolved",
  "thread.guest_request",
  "thread.guest_request_resolved",
  "pr.watch_wake",
  "workflow.run_started",
  "workflow.needs_input",
  "workflow.input_resolved",
  "workflow.run_paused",
  "workflow.run_resumed",
  "workflow.run_ended",
];

const clientInfo = { name: "talia-recorder", version: "1.0.0" };

/** A listing holds every event type in full, which events.json has; here its name stands for it. */
const cut = (body: any) =>
  body?.result?.events?.[0]?.inputSchema === undefined
    ? body
    : {
        ...body,
        result: { ...body.result, events: body.result.events.map((event: any) => event.name) },
      };
const meta = {
  "io.modelcontextprotocol/protocolVersion": "2026-07-28",
  "io.modelcontextprotocol/clientCapabilities": {},
  "io.modelcontextprotocol/clientInfo": clientInfo,
};

const DROPPED = new Set(["date", "connection", "keep-alive", "content-length", "transfer-encoding"]);

it.effect("talia: MCP events", () =>
  Effect.scoped(
    Effect.gen(function* () {
      yield* TestClock.setTime(T0);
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
      const address = (yield* HttpServer.HttpServer).address as { readonly port: number };

      const steps: Array<unknown> = [];
      let id = 0;
      const headersFor = (
        caller: CallerName,
        method: string,
        name: unknown,
      ): Record<string, string> => ({
        accept: "application/json, text/event-stream",
        authorization: `Bearer ${tokenOf(caller)}`,
        "mcp-method": method,
        "mcp-protocol-version": "2026-07-28",
        ...(typeof name === "string" ? { "mcp-name": name } : {}),
      });
      const call = Effect.fn("talia.call")(function* (
        label: string,
        method: string,
        params: Record<string, unknown> = {},
        caller: CallerName = "outside-client",
      ) {
        const body = {
          jsonrpc: "2.0",
          id: (id += 1),
          method,
          params: { ...params, _meta: meta },
        };
        const headers = headersFor(caller, method, params.name);
        const response = yield* http.post("/mcp", {
          headers,
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
        const text = yield* response.text;
        const parsed = parseBody(response.headers["content-type"], text);
        steps.push({
          op: "call",
          label,
          caller,
          request: { headers, body },
          response: {
            status: response.status,
            contentType: response.headers["content-type"] ?? null,
            body: cut(parsed.value),
          },
        });
        return parsed.value as any;
      });

      const publish = Effect.fn("talia.publish")(function* (event: unknown) {
        const decoded = Schema.decodeUnknownSync(Schema.toCodecJson(MilestoneEvent))(event);
        expect(encodeMilestone(decoded)).toEqual(event);
        yield* hub.publish(decoded);
        steps.push({ op: "publish", event: encodeMilestone(decoded) });
      });

      // What the server tells of itself, with Workflows on.
      yield* settings.updateSettings({ workflowsEnabled: true });
      const listed = yield* call("events/list", "events/list");
      expect(listed.result.events.length).toBe(12);
      writeJson("events.json", listed.result.events);
      yield* call("events/list, an agent of a thread", "events/list", {}, "thread-claude");
      yield* call("events/list with a cursor", "events/list", { cursor: "x" });
      yield* call("server/discover", "server/discover");
      yield* settings.updateSettings({ workflowsEnabled: false });
      yield* call("events/list without Workflows", "events/list");
      yield* call("events/poll of a workflow event without Workflows", "events/poll", {
        name: "workflow.run_started",
        cursor: `${epoch}.0`,
      });
      yield* settings.updateSettings({ workflowsEnabled: true });

      // Nothing yet, and from now.
      yield* call("events/poll before anything, from now", "events/poll", {
        name: "thread.run_settled",
      });
      for (const event of published) yield* publish(event);

      for (const name of types) {
        yield* call(`events/poll ${name}`, "events/poll", { name, cursor: `${epoch}.0` });
        yield* call(`events/poll ${name} with children`, "events/poll", {
          name,
          cursor: `${epoch}.0`,
          arguments: { includeSubagentChildren: true },
        });
      }
      const poll = (label: string, params: Record<string, unknown>, caller?: CallerName) =>
        call(label, "events/poll", { name: "thread.run_settled", ...params }, caller);
      const from = `${epoch}.0`;
      yield* poll("from now", { cursor: null });
      yield* poll("without a cursor", {});
      yield* poll("a cursor of another server", { cursor: "x.1" });
      yield* poll("one at a time", { cursor: from, maxEvents: 1 });
      yield* poll("from the first one's cursor", { cursor: `${epoch}.1`, maxEvents: 1 });
      yield* poll("more than the hub keeps", { cursor: from, maxEvents: 5000 });
      yield* TestClock.adjust(10_000);
      steps.push({ op: "advance", ms: 10_000 });
      yield* poll("only the young", { cursor: from, maxAgeMs: 9_998 });
      yield* poll("none young enough", { cursor: from, maxAgeMs: 0 });
      yield* poll("projects", { cursor: from, arguments: { projectIds: ["project:two"] } });
      yield* poll("threads", { cursor: from, arguments: { threadIds: ["thread:parent"] } });
      yield* poll("no threads", { cursor: from, arguments: { threadIds: [] } });
      yield* poll("workflow runs", {
        cursor: from,
        arguments: { workflowRunIds: ["workflow-run:a"] },
      });
      yield* poll("a padded id", { cursor: from, arguments: { projectIds: [" project:two "] } });
      yield* call("events/poll of a workflow event by project", "events/poll", {
        name: "workflow.run_started",
        cursor: from,
        arguments: { projectIds: ["project:two"], threadIds: ["x"] },
      });
      yield* call("events/poll workflows by name", "events/poll", {
        name: "workflow.run_started",
        cursor: from,
        arguments: { workflows: ["triage"], includeSubagentChildren: true },
      });
      yield* poll("an argument nobody has", { cursor: from, arguments: { nobody: 1 } });
      yield* poll("workflows of a thread event", { cursor: from, arguments: { workflows: ["x"] } });
      yield* poll("arguments null", { cursor: from, arguments: null });

      // Refusals.
      for (const [label, arguments_] of [
        ["projectIds is text", { projectIds: "x" }],
        ["projectIds holds nothing", { projectIds: [""] }],
        ["projectIds holds spaces", { projectIds: ["  "] }],
        ["threadIds holds a number", { threadIds: [5] }],
        ["threadIds is null", { threadIds: null }],
        ["includeSubagentChildren is text", { includeSubagentChildren: "yes" }],
        ["workflowRunIds is a number", { workflowRunIds: 5 }],
        ["two wrong", { projectIds: 5, threadIds: 6 }],
      ] as const) {
        yield* poll(label, { cursor: from, arguments: arguments_ });
      }
      yield* call("events/poll, workflows holds nothing", "events/poll", {
        name: "workflow.run_started",
        arguments: { workflows: [""] },
      });
      yield* poll("arguments is a list", { arguments: [] });
      yield* poll("arguments is text", { arguments: "x" });
      yield* poll("maxEvents is zero", { maxEvents: 0 });
      yield* poll("maxEvents is a fraction", { maxEvents: 1.5 });
      yield* poll("maxEvents is text", { maxEvents: "1" });
      yield* poll("maxEvents is null", { maxEvents: null });
      yield* poll("maxAgeMs is negative", { maxAgeMs: -1 });
      yield* poll("maxAgeMs is null", { maxAgeMs: null });
      yield* poll("cursor is a number", { cursor: 5 });
      yield* call("events/poll without a name", "events/poll", {});
      yield* call("events/poll of an unknown event", "events/poll", { name: "thread.nothing" });
      yield* poll("an agent of a thread", { cursor: from }, "thread-claude");
      yield* call("events/subscribe by an agent", "events/subscribe", {
        name: "thread.run_settled",
        delivery: { url: "https://example.com/hook" },
      }, "thread-claude");

      // --- streams ---------------------------------------------------------------------------

      const open = (label: string, params: Record<string, unknown>, caller: CallerName = "outside-client") =>
        Effect.gen(function* () {
          const body = {
            jsonrpc: "2.0",
            id: (id += 1),
            method: "events/stream",
            params: { ...params, _meta: meta },
          };
          const headers = headersFor(caller, "events/stream", params.name);
          const abort = new AbortController();
          const response = yield* Effect.promise(() =>
            fetch(`http://127.0.0.1:${address.port}/mcp`, {
              method: "POST",
              headers: { ...headers, "content-type": "application/json" },
              body: JSON.stringify(body),
              signal: abort.signal,
            }),
          );
          const reader = response.body!.getReader();
          const decoder = new TextDecoder();
          let text = "";
          let done = false;
          const read: Array<unknown> = [];
          const record = {
            op: "stream",
            label,
            caller,
            request: { headers, body },
            status: response.status,
            contentType: response.headers.get("content-type"),
            headers: [...response.headers.keys()].filter((key) => !DROPPED.has(key)).toSorted(),
          };
          /** The next `count` blocks of the stream, as text, so the framing is recorded too. */
          const take = (count: number) =>
            Effect.promise(async () => {
              const blocks: Array<string> = [];
              while (blocks.length < count) {
                const end = text.indexOf("\n\n");
                if (end !== -1) {
                  blocks.push(text.slice(0, end));
                  text = text.slice(end + 2);
                  continue;
                }
                if (done) break;
                const next = await Promise.race([
                  reader.read(),
                  new Promise<"late">((resolve) => setTimeout(() => resolve("late"), 3000)),
                ]);
                if (next === "late") throw new Error(`${label}: nothing came after ${read.length}`);
                if (next.done) done = true;
                else text += decoder.decode(next.value, { stream: true });
              }
              read.push(...blocks);
              return blocks;
            });
          const took = (count: number) =>
            Effect.map(take(count), (blocks) => {
              steps.push({ op: "took", label, blocks });
              return blocks;
            });
          const close = Effect.sync(() => abort.abort());
          // All that is left, up to the end of the response.
          const ended = Effect.map(take(10), (blocks) => {
            steps.push({ op: "ended", label, blocks, done });
          });
          steps.push(record);
          return { took, close, ended };
        });

      const plain = yield* open("from now", { name: "thread.run_settled" });
      yield* plain.took(1);
      yield* publish(settled(20));
      yield* plain.took(1);
      // Nothing of another type is sent, but the heartbeat carries the position after it.
      yield* publish({
        ...workflowEnvelope("workflow.run_resumed:workflow-run:c", 21, "workflow-run:c", null),
        type: "workflow.run_resumed",
      });
      yield* Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 200)));
      yield* TestClock.adjust(30_000);
      steps.push({ op: "advance", ms: 30_000 });
      // Upstream's transport writes comments of its own between them.
      yield* plain.took(3);
      yield* plain.close;

      const replay = yield* open("replay", {
        name: "thread.run_settled",
        cursor: `${epoch}.1`,
        arguments: { threadIds: ["thread:parent"] },
        heartbeatMs: 5,
      });
      yield* replay.took(2);
      yield* replay.close;

      const behind = yield* open("a cursor of another server", {
        name: "thread.needs_input",
        cursor: "x.1",
        heartbeatMs: 10_000_000,
      });
      yield* behind.took(2);
      yield* behind.close;

      for (const [label, params] of [
        ["an unknown event", { name: "thread.nothing" }],
        ["wrong arguments", { name: "thread.run_settled", arguments: { projectIds: 5 } }],
        ["heartbeatMs is text", { name: "thread.run_settled", heartbeatMs: "1" }],
      ] as const) {
        const refused = yield* open(label, params);
        yield* refused.ended;
      }
      const agent = yield* open("an agent of a thread", { name: "thread.run_settled" }, "thread-claude");
      yield* agent.ended;

      const live = yield* open("revoked", { name: "thread.run_settled" });
      yield* live.took(1);
      yield* Deferred.succeed(revoked, undefined);
      steps.push({ op: "revoke" });
      yield* live.ended;

      // The sessions protocol has no events.
      const initialized = yield* http.post("/mcp", {
        headers: {
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${tokenOf("outside-client")}`,
        },
        body: HttpBody.text(
          JSON.stringify({
            jsonrpc: "2.0",
            id: (id += 1),
            method: "initialize",
            params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo },
          }),
          "application/json",
        ),
      });
      const initializeText = yield* initialized.text;
      const older = yield* http.post("/mcp", {
        headers: {
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${tokenOf("outside-client")}`,
          "mcp-protocol-version": "2025-06-18",
          "mcp-session-id": initialized.headers["mcp-session-id"]!,
        },
        body: HttpBody.text(
          JSON.stringify({ jsonrpc: "2.0", id: (id += 1), method: "events/list" }),
          "application/json",
        ),
      });
      steps.push({
        op: "sessions",
        initialize: JSON.parse(initializeText),
        list: parseBody(older.headers["content-type"], yield* older.text).value,
      });

      writeJson("wire/events.json", { ...header(), startedAt: iso(0), steps });
    }),
  ).pipe(Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
