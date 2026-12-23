// talia: records what upstream's MCP endpoint says while a tool asks the person behind its
// client to approve something (`McpClientInput.askApproval`). Not upstream code.
//
// A toolkit of one tool, `ask`, is served as upstream serves its own. It asks and answers with
// what came of it. A client with a session is asked over the call's own stream; one without is
// asked by the call's answer. Writes wire/client-input.json under TALIA_DUMP_DIR.
import { NodeHttpServer } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { expect, it } from "@effect/vitest";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import { EnvironmentId, ProviderInstanceId, ThreadId } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { Tool, Toolkit } from "effect/ai";
import { HttpRouter, HttpServer } from "effect/http";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { descriptorOf } from "../peer/PeerLinks.testkit.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as McpClientInput from "./McpClientInput.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import * as McpToolAccess from "./McpToolAccess.ts";
import { writeJson } from "./TaliaMcpDump.ts";

const AskToolkit = Toolkit.make(
  Tool.make("ask", {
    description: "Asks for approval.",
    success: Schema.Struct({ answer: Schema.String }),
  }),
);

const descriptor = descriptorOf(EnvironmentId.make("environment-asking"), "asking");
const layerRegistry = McpSessionRegistry.layer.pipe(
  Layer.provide(
    Layer.succeed(ServerEnvironment.ServerEnvironment, {
      getEnvironmentId: Effect.succeed(descriptor.environmentId),
      getDescriptor: Effect.succeed(descriptor),
    }),
  ),
  Layer.provide(NodeCrypto.layer),
);

const thread = ThreadId.make("thread-asking");
/** Its adapter shows talia's own requests, so only the person's answer approves. */
const shown = ProviderInstanceId.make("claudeAgent");
/** Its adapter does not, so the client's reply is all there is. */
const unshown = ProviderInstanceId.make("codex");

interface Wire {
  readonly label: string;
  readonly send: unknown;
  readonly headers: Record<string, string>;
  status?: number;
  type?: string | null;
  body?: string;
}

it.live(
  "talia: client input",
  () =>
    Effect.gen(function* () {
      const registryContext = yield* Layer.build(layerRegistry);
      const registry = Context.get(registryContext, McpSessionRegistry.McpSessionRegistry);
      const sessionsContext = yield* Layer.build(
        McpProviderSessions.layer.pipe(Layer.provide(NodeCrypto.layer)),
      );
      const sessions = Context.get(sessionsContext, McpProviderSessions.McpProviderSessions);
      yield* sessions.showsApprovalRequests(shown);
      const token = Effect.fnUntraced(function* (instance: ProviderInstanceId) {
        const issued = yield* registry.issue({
          threadId: thread,
          providerInstanceId: instance,
          capabilities: new Set(["orchestration"]),
        });
        return issued.config.authorizationHeader.slice("Bearer ".length);
      });
      const layerServer = McpHttpServer.layerMcpTransport(
        McpHttpServer.toolkitRegistration(
          AskToolkit,
          McpToolAccess.toLayer(AskToolkit, {
            ask: McpToolAccess.reads(() =>
              McpClientInput.askApproval({ key: "go", state: "state 1", message: "Run it?" }).pipe(
                Effect.map((answer) => ({ answer })),
              ),
            ),
          }),
        ),
      ).pipe(
        Layer.provide(ServerSettings.layerTest()),
        Layer.provide(Layer.succeedContext(registryContext)),
        Layer.provide(Layer.succeedContext(sessionsContext)),
      );
      yield* HttpRouter.serve(layerServer, {
        disableListenLog: true,
        disableLogger: true,
      }).pipe(Layer.build);
      const server = yield* HttpServer.HttpServer;
      const address = server.address as { readonly port: number };
      const url = `http://127.0.0.1:${address.port}/mcp`;

      const cases: Array<{
        name: string;
        instance: string;
        exchanges: Array<Wire>;
        /** What was left for the adapter while the call waited. */
        kept?: unknown;
      }> = [];

      /** Reads a response's text until `enough`, or to its end. */
      const reading = (response: Response) => {
        const reader = response.body?.getReader();
        const decoder = new TextDecoder();
        let text = "";
        return async (enough: (text: string) => boolean) => {
          while (reader !== undefined && !enough(text)) {
            const { done, value } = await reader.read();
            if (done) break;
            text += decoder.decode(value, { stream: true });
          }
          return text;
        };
      };
      const post = async (
        bearer: string,
        label: string,
        send: unknown,
        headers: Record<string, string> = {},
      ) => {
        const response = await fetch(url, {
          method: "POST",
          headers: {
            authorization: `Bearer ${bearer}`,
            accept: "application/json, text/event-stream",
            "content-type": "application/json",
            ...headers,
          },
          body: JSON.stringify(send),
        });
        const wire: Wire = {
          label,
          send,
          headers,
          status: response.status,
          type: response.headers.get("content-type"),
        };
        return { response, wire, read: reading(response) };
      };
      const whole = () => false;

      const initialize = async (bearer: string, capabilities: object) => {
        const sent = await post(bearer, "initialize", {
          jsonrpc: "2.0",
          id: 0,
          method: "initialize",
          params: {
            protocolVersion: "2025-06-18",
            capabilities,
            clientInfo: { name: "mcp-test", version: "1" },
          },
        });
        await sent.read(whole);
        return {
          "mcp-session-id": sent.response.headers.get("mcp-session-id") ?? "",
          "mcp-protocol-version": "2025-06-18",
        };
      };
      const call = (id: unknown) => ({
        jsonrpc: "2.0",
        id,
        method: "tools/call",
        params: { name: "ask", arguments: {} },
      });

      /** One session's call: what the server asks, what is replied, and what follows. */
      const inSession = (
        name: string,
        instance: ProviderInstanceId,
        options: {
          readonly capabilities?: object;
          readonly reply?: (id: unknown) => unknown;
          /** The person's answer in the app, before the client replies. */
          readonly person?: boolean;
          readonly instead?: "cancel" | "delete";
        },
      ) =>
        Effect.gen(function* () {
          const bearer = yield* token(instance);
          const exchanges: Array<Wire> = [];
          const session = yield* Effect.promise(() =>
            initialize(bearer, options.capabilities ?? { elicitation: {} }),
          );
          const asked = yield* Effect.promise(() => post(bearer, "call", call(1), session));
          exchanges.push(asked.wire);
          if (!(asked.wire.type ?? "").startsWith("text/event-stream")) {
            asked.wire.body = yield* Effect.promise(() => asked.read(whole));
            cases.push({ name, instance, exchanges });
            return;
          }
          const first = yield* Effect.promise(() => asked.read((text) => text.includes("\n\n")));
          const request = JSON.parse(first.split("data: ")[1]!.split("\n\n")[0]!);
          const kept = yield* sessions.findApprovalRequest(thread, "Run it?");
          if (options.person !== undefined) {
            yield* sessions.answerApprovalRequests(thread, "Run it?", options.person);
          }
          if (options.instead === "cancel") {
            const sent = yield* Effect.promise(() =>
              post(
                bearer,
                "cancelled",
                { jsonrpc: "2.0", method: "notifications/cancelled", params: { requestId: 1 } },
                session,
              ),
            );
            sent.wire.body = yield* Effect.promise(() => sent.read(whole));
            exchanges.push(sent.wire);
          } else if (options.instead === "delete") {
            yield* Effect.promise(() =>
              fetch(url, {
                method: "DELETE",
                headers: { authorization: `Bearer ${bearer}`, ...session },
              }),
            );
          } else {
            const reply = yield* Effect.promise(() =>
              post(bearer, "reply", options.reply!(request.id), session),
            );
            reply.wire.body = yield* Effect.promise(() => reply.read(whole));
            exchanges.push(reply.wire);
          }
          asked.wire.body = yield* Effect.promise(() => asked.read(whole));
          cases.push({
            name,
            instance,
            exchanges,
            kept: kept === undefined ? null : { message: kept.message, state: kept.state },
          });
          // Nothing is left behind for the next case.
          expect(yield* sessions.findApprovalRequest(thread, "Run it?")).toBeUndefined();
        });

      const answered = (action: string) => (id: unknown) => ({
        jsonrpc: "2.0",
        id,
        result: { action },
      });

      yield* inSession("accepted by the client alone", unshown, { reply: answered("accept") });
      yield* inSession("declined by the client", unshown, { reply: answered("decline") });
      yield* inSession("dismissed by the client", unshown, { reply: answered("cancel") });
      yield* inSession("an error for a reply", unshown, {
        reply: (id) => ({ jsonrpc: "2.0", id, error: { code: -32603, message: "no" } }),
      });
      yield* inSession("an answer that is none", unshown, { reply: answered("yes") });
      yield* inSession("approved in the app", shown, {
        person: true,
        reply: answered("accept"),
      });
      yield* inSession("refused in the app, accepted by the client", shown, {
        person: false,
        reply: answered("accept"),
      });
      yield* inSession("accepted by the client with no answer in the app", shown, {
        reply: answered("accept"),
      });
      yield* inSession("a client that asks nobody", shown, { capabilities: {} });
      yield* inSession("a client that only opens pages", shown, {
        capabilities: { elicitation: { url: {} } },
      });
      yield* inSession("the call is cancelled", shown, { instead: "cancel" });
      yield* inSession("the session ends", shown, { instead: "delete" });

      /** A client without a session: asked by the answer, it calls again. */
      const sessionless = (name: string, instance: ProviderInstanceId, rounds: ReadonlyArray<Round>) =>
        Effect.gen(function* () {
          const bearer = yield* token(instance);
          const exchanges: Array<Wire> = [];
          let state: string | undefined;
          for (const round of rounds) {
            if (round.person !== undefined) {
              yield* sessions.answerApprovalRequests(thread, "Run it?", round.person);
            }
            const continuation =
              round.action === undefined
                ? {}
                : {
                    inputResponses: { go: { action: round.action } },
                    requestState: round.state ?? state,
                  };
            const sent = yield* Effect.promise(() =>
              post(
                bearer,
                "call",
                {
                  jsonrpc: "2.0",
                  id: 1,
                  method: "tools/call",
                  params: {
                    name: "ask",
                    arguments: {},
                    ...continuation,
                    _meta: {
                      "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                      "io.modelcontextprotocol/clientCapabilities": round.capabilities ?? {
                        elicitation: { form: {} },
                      },
                      "io.modelcontextprotocol/clientInfo": { name: "mcp-test", version: "1" },
                    },
                  },
                },
                {
                  "mcp-method": "tools/call",
                  "mcp-name": "ask",
                  "mcp-protocol-version": "2026-07-28",
                },
              ),
            );
            const body = yield* Effect.promise(() => sent.read(whole));
            sent.wire.body = body;
            state = JSON.parse(body).result?.requestState ?? state;
            exchanges.push(sent.wire);
          }
          cases.push({ name, instance, exchanges });
        });

      yield* sessionless("sessionless: accepted by the client alone", unshown, [
        {},
        { action: "accept" },
      ]);
      yield* sessionless("sessionless: declined", unshown, [{}, { action: "decline" }]);
      yield* sessionless("sessionless: approved in the app, once", shown, [
        {},
        { person: true, action: "accept" },
        { action: "accept" },
      ]);
      yield* sessionless("sessionless: accepted with no answer in the app", shown, [
        {},
        { action: "accept" },
      ]);
      yield* sessionless("sessionless: an answer to another state", unshown, [
        {},
        { action: "accept", state: "state 0" },
      ]);
      yield* sessionless("sessionless: a client that asks nobody", unshown, [
        { capabilities: {} },
      ]);

      writeJson("wire/client-input.json", { cases });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);

interface Round {
  readonly action?: string;
  readonly state?: string;
  readonly person?: boolean;
  readonly capabilities?: object;
}
