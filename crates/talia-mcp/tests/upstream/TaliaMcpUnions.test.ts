// talia: records what upstream's MCP endpoint says to arguments that have to be one of several
// shapes. Not upstream code. See record.sh.
//
// Where a parameter is a union of objects, upstream's decoder picks the option by the values
// of its literals. One call per option is here, and the ways a webhook filter can fit none.
// The services behind the tools are mocks: a call that gets past the decoder waits on one
// and is recorded as `null`.
//
// `t3_thread_import` is only for a linked environment, and is asked as one.
//
// Writes unions.json: [tool, arguments, what the decoder says | null].
import { NodeHttpServer } from "@effect/platform-node";
import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";
import * as FeatureFlags from "@t3tools/shared/FeatureFlags";

import * as McpHttpServer from "./McpHttpServer.ts";
import * as ServerSettings from "../serverSettings.ts";
import { parseBody, writeText } from "./TaliaMcpDump.ts";
import {
  callers,
  layerRegistry,
  tokenOf,
  toolHandlerServices,
} from "./TaliaMcpServices.ts";

const scheduled = (schedule: object) => ["schedule_task", { title: "t", prompt: "p", schedule }];
const filtered = (...filters: ReadonlyArray<object>) =>
  scheduled({ type: "webhook", filters });

const icons = [
  { kind: "lucide", name: "star", color: "red" },
  { kind: "emoji", emoji: "🚀" },
  { kind: "monogram", text: "AB", color: "blue" },
];

const server = (fields: object) => [
  "t3_mcp_server_update",
  { name: "a", server: { command: "x", ...fields } },
];
const remote = (fields: object) => [
  "t3_mcp_server_update",
  { name: "a", server: { url: "https://example.com/mcp", ...fields } },
];
const values = [
  "plain",
  { secretRef: "r" },
  { secretRef: "r", prefix: "Bearer " },
  { stored: true },
  {},
  { prefix: "p" },
  { stored: false },
  7,
];

const widget = (element: object) => ["t3_widget_set", { title: "t", elements: [element] }];
const press = { type: "url", url: "https://example.com/" };

const path = "body.action";
const cases = [
  // Webhook filters: every option, then what fits none.
  filtered({ path, op: "equals", value: "a" }),
  filtered({ path, op: "notEquals", value: "a" }),
  filtered({ path, op: "startsWith", value: "a" }),
  filtered({ path, op: "in", value: ["a", "b"] }),
  filtered({ path, op: "exists" }),
  filtered({ path, op: "exists", value: "a" }),
  filtered({ path, op: "equals", value: "a" }, { path, op: "in", value: ["a"] }),
  filtered({ path, op: "contains", value: "a" }),
  filtered({ path, op: "contains" }),
  filtered({ path, op: 7, value: "a" }),
  filtered({ path, value: "a" }),
  filtered({ path }),
  filtered({}),
  filtered({ path, op: "in", value: "a" }),
  filtered({ path, op: "in", value: [] }),
  filtered({ path, op: "in", value: [1] }),
  filtered({ path, op: "in" }),
  filtered({ op: "in", value: ["a"] }),
  filtered({ path, op: "equals", value: ["a"] }),
  filtered({ path, op: "equals" }),
  filtered({ path, op: "startsWith", value: 1 }),
  filtered({ path: 1, op: "equals", value: "a" }),
  filtered({ path, op: "exists" }, { path, op: "like" }),
  filtered(7 as never),

  // The other unions, one call for each option.
  scheduled({ type: "interval", everyMs: 60_000 }),
  scheduled({ type: "fixed_time", timeOfDay: "09:00", weekdays: [1] }),
  scheduled({ type: "once", runAt: "2026-12-24T09:00:00.000Z" }),
  scheduled({ type: "webhook" }),
  scheduled({
    type: "webhook",
    signature: { header: "x-signature", encoding: "hex", prefix: "" },
    maxDeliveryAgeMinutes: 5,
    dedupe: {
      replayKey: "{{body.id}}",
      coalesceKey: "{{body.pr}}",
      coalesceWindowSeconds: 60,
    },
  }),
  ["delegate_task", { task: "t", target: { providerInstanceId: "codex", model: "m" } }],
  ["delegate_task", { task: "t", target: { driverKind: "codex", options: { effort: "high", fast: true } } }],
  ["delegate_task", { task: "t", target: { environmentId: "e", projectId: "p" } }],
  ["preview_navigate", { target: { kind: "url", url: "https://example.com/" } }],
  ["preview_navigate", { target: { kind: "environment-port", port: 3000 } }],
  ["preview_navigate", { target: { kind: "environment-port", port: 3000, protocol: "https", path: "/a" } }],
  ["t3_attachment_prepare_upload", { upload: { type: "image", name: "a.png", mimeType: "image/png", sizeBytes: 4 } }],
  ["t3_attachment_prepare_upload", { upload: { type: "file", name: "a.bin", mimeType: "application/octet-stream", sizeBytes: 4 } }],
  ["t3_attachment_prepare_upload", { upload: { type: "file", name: "a.png", mimeType: "image/png", sizeBytes: 20_000_000 } }],
  ...icons.map((projectIcon) => ["t3_project_update", { projectId: "p", projectIcon }]),
  ...icons.map((icon) => ["t3_thread_group", { action: "group", group: { id: "g", name: "n", icon } }]),
  ...icons.map((icon) => [
    "t3_thread_import",
    {
      source: { environmentId: "e", threadId: "t", handoffId: "h" },
      title: "t",
      modelSelection: { instanceId: "codex", model: "m" },
      messages: [],
      group: { id: "g", name: "n", icon },
    },
  ]),
  ["t3_thread_transfer", { action: "fork", sourcePoint: { type: "latest_stable" } }],
  ["t3_thread_transfer", { action: "fork", sourcePoint: { type: "run", runId: "r" } }],
  ["t3_thread_transfer", { action: "fork", sourcePoint: { type: "checkpoint", checkpointId: "c" } }],
  widget({ type: "text", text: "a", style: "title" }),
  widget({ type: "gauge", label: "a", value: 0.5 }),
  widget({ type: "list", items: [{ text: "a", done: true }] }),
  widget({ type: "row", items: [{ type: "text", text: "a" }, { type: "button", label: "b", action: press }] }),
  widget({ type: "button", label: "a", action: { type: "prompt", text: "go" } }),
  widget({ type: "button", label: "a", action: { type: "runTask", scheduledTaskId: "s" } }),
  widget({ type: "counter", label: "a", value: 3, step: 1 }),

  // The values of a configured MCP server, which have no literal to choose by.
  ...values.map((value) => server({ env: { A: value } })),
  ...values.map((value) => remote({ headers: { A: value } })),
  ...values.map((clientSecret) => remote({ oauth: { clientId: "c", clientSecret } })),
  ["t3_mcp_server_update", { name: "a", server: null }],
  // Refused, which shows that a call of the link is decoded at all.
  [
    "t3_thread_import",
    {
      source: { environmentId: "e", threadId: "t", handoffId: "h" },
      title: 7,
      modelSelection: { instanceId: "codex", model: "m" },
      messages: [],
    },
  ],
  // A null where no option of a union says it may stand.
  [
    "t3_thread_import",
    {
      source: { environmentId: "e", threadId: "t", handoffId: "h" },
      title: "t",
      modelSelection: { instanceId: null, model: "m" },
      messages: [],
    },
  ],
] as ReadonlyArray<readonly [string, object]>;

const linked = {
  ...callers["outside-client"],
  client: { ...callers["outside-client"].client, linked: true },
};
const layerLinked = Layer.succeed(McpHttpServer.McpClientAuthenticator, {
  authenticate: (request) =>
    Effect.succeed(
      request.headers.authorization === `Bearer ${tokenOf("outside-client")}` ? linked : undefined,
    ),
});

it.live(
  "records how a union is decoded",
  () =>
    Effect.scoped(
      Effect.gen(function* () {
        const handlers = yield* Layer.build(
          Layer.mergeAll(toolHandlerServices, FeatureFlags.layerTest({ homeWidgets: true })),
        );
        yield* HttpRouter.serve(
          McpHttpServer.layer.pipe(
            Layer.provide(layerRegistry),
            Layer.provide(layerLinked),
            Layer.provide(Layer.succeedContext(handlers)),
          ),
          { disableListenLog: true, disableLogger: process.env.TALIA_MCP_LOG !== "1" },
        ).pipe(Layer.build);
        const settings = yield* ServerSettings.ServerSettingsService.pipe(
          Effect.provide(handlers),
        );
        yield* settings.updateSettings({ threadGroupsEnabled: true });
        const http = yield* HttpClient.HttpClient;
        let id = 0;
        const send = Effect.fn("talia.send")(function* (
          headers: Record<string, string>,
          method: string,
          params: unknown,
        ) {
          const response = yield* http.post("/mcp", {
            headers: { accept: "application/json, text/event-stream", ...headers },
            body: HttpBody.text(
              JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }),
              "application/json",
            ),
          });
          const parsed = parseBody(response.headers["content-type"], yield* response.text);
          return { response, body: parsed.value as any };
        });
        const open = Effect.fn("talia.open")(function* (token: string) {
          const headers = { authorization: `Bearer ${token}` };
          const opened = yield* send(headers, "initialize", {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo: { name: "talia-recorder", version: "1.0.0" },
          });
          return {
            ...headers,
            "mcp-protocol-version": "2025-06-18",
            "mcp-session-id": opened.response.headers["mcp-session-id"]!,
          };
        });
        const thread = yield* open(tokenOf("thread-claude"));
        const link = yield* open(tokenOf("outside-client"));

        const lines: Array<string> = [];
        for (const [name, args] of cases) {
          const headers = name === "t3_thread_import" ? link : thread;
          const answer = yield* send(headers, "tools/call", { name, arguments: args }).pipe(
            Effect.timeoutOption("2 seconds"),
          );
          const error = Option.getOrUndefined(answer)?.body?.error;
          const prefix = `Invalid parameters for tool '${name}': `;
          const message = String(error?.message ?? "").startsWith(prefix)
            ? error.message.slice(prefix.length)
            : null;
          lines.push(JSON.stringify([name, args, message]));
        }
        writeText("unions.json", `[\n${lines.join(",\n")}\n]\n`);
      }),
    ).pipe(Effect.provide(NodeHttpServer.layerTest)),
  600_000,
);
