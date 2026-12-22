// talia: records what upstream answers for write_pull_request_guides and
// read_pull_request_guide, and what it asks the guide service. Not upstream code. See record.sh.
//
// The MCP server and the tools are upstream's. The threads, the projects and the guide service
// behind them are made up.
//
// Writes wire/guide-tools.json: the projects, the scripted answers, and each call with its
// result and what it asked the guide service.
import { NodeHttpServer } from "@effect/platform-node";
import { it } from "@effect/vitest";
import { ProjectId, PullRequestUnavailableError } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { OrchestratorV2 } from "../orchestration-v2/Orchestrator.ts";
import { ProjectService } from "../project/ProjectService.ts";
import { PullRequestReviewGuideService } from "../pullRequest/PullRequestReviewGuideService.ts";
import { PullRequestService } from "../pullRequest/PullRequestService.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import type * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import {
  callers as shared,
  claude,
  forgeProject,
  layerOutsideClients,
  liveShell,
  noForgeProject,
  threadScope,
  tokenOf,
  toolHandlerServices,
} from "./TaliaMcpServices.ts";

const identity = (name: string) => ({
  canonicalKey: `github.com/acme/${name.toLowerCase()}`,
  locator: {
    source: "git-remote",
    remoteName: "origin",
    remoteUrl: `https://github.com/Acme/${name}.git`,
  },
  displayName: `Acme/${name}`,
  provider: "github",
  owner: "Acme",
  name,
});
const row = (id: string, root: string, of: unknown) => ({
  id,
  title: id,
  workspaceRoot: root,
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
  repositoryIdentity: of,
});
const projects = [
  row(forgeProject, "/work/app", identity("App")),
  row("project:lib", "/work/lib", identity("Lib")),
  row(noForgeProject, "/work/plain", null),
];

const sha = "1".repeat(40);
const guide = (head: string) => ({
  headSha: head,
  generatedAt: "2026-01-01T00:00:00.000Z",
  modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-5-5" },
  stops: [
    {
      title: "Where to start",
      summary: "Before and after.",
      attention: { kind: "risk", note: "The call to make" },
      excerpts: [{ path: "a.txt", side: "new", start: 1, end: 2, caption: "" }],
      files: [{ path: "b.txt" }, { path: "c.txt", note: "moved" }],
      notes: [],
      questions: [],
    },
  ],
});

/** What the guide service answers about pull request `number`. */
const answers: Record<string, unknown> = {
  "7": {
    started: true,
    get: { guide: guide(sha), run: null, currentHeadSha: sha },
  },
  "8": {
    started: false,
    get: {
      guide: guide(sha),
      run: { _tag: "Running", headSha: "2".repeat(40), startedAt: "2026-01-01T00:01:00.000Z" },
      currentHeadSha: "2".repeat(40),
    },
  },
  "9": {
    error: { _tag: "PullRequestOperationError", operation: "generateReviewGuide", detail: "Review guides are off." },
    get: {
      guide: null,
      run: {
        _tag: "Failed",
        headSha: sha,
        failedAt: "2026-01-01T00:02:00.000Z",
        detail: "The agent gave no answer.",
      },
      currentHeadSha: null,
    },
  },
  "10": { error: { _tag: "PullRequestUnavailableError", reason: "repository-without-project" } },
  "11": { error: { _tag: "PullRequestUnavailableError", reason: "cli-unauthenticated" } },
};

const asked: Array<unknown> = [];
const answered = (method: "generate" | "get", reference: any) =>
  Effect.suspend(() => {
    asked.push({ method, reference });
    const known = answers[String(reference.number)] as any;
    if (known.error !== undefined && (method === "generate" || known.get === undefined)) {
      const { _tag, ...fields } = known.error;
      return Effect.fail(
        _tag === "PullRequestUnavailableError"
          ? new PullRequestUnavailableError(fields)
          : ({ _tag, ...fields, message: `${fields.operation}: ${fields.detail}` } as never),
      );
    }
    return Effect.succeed(
      method === "get" ? known.get : { ...known.get, started: known.started },
    );
  });

const scopes: Record<string, McpInvocationContext.McpInvocationScope> = {
  agent: shared["thread-claude"],
  other: threadScope("claude-no-forge", claude, ["orchestration", "pull-requests"]),
  bare: threadScope("bare", claude, ["orchestration"]),
  outside: shared["outside-client"],
};

interface Call {
  readonly label: string;
  readonly caller: string;
  readonly tool: string;
  readonly arguments: Record<string, unknown>;
}
const call = (tool: string) => (label: string, args: Record<string, unknown>, caller = "agent"): Call => ({
  label,
  caller,
  tool,
  arguments: args,
});
const write = call("write_pull_request_guides");
const read = call("read_pull_request_guide");
const url = (number: number, repository = "Acme/App") => ({
  url: `https://github.com/${repository}/pull/${number}`,
});
const calls: ReadonlyArray<Call> = [
  write("write one by url and one by name", {
    pullRequests: [url(7), { host: "github.com", repository: "acme/app", number: 8 }],
  }),
  write("write by number alone", { pullRequests: [{ number: 7 }] }),
  write("write in another project's repository", { pullRequests: [url(7, "Acme/Lib")] }),
  write("write what no project holds", { pullRequests: [url(7, "Other/Thing")] }),
  write("write what names nothing", {
    pullRequests: [{ repository: "acme/app" }, { url: "https://example.com/x" }, url(7)],
  }),
  write("write what the service refuses", { pullRequests: [url(9), url(10), url(11)] }),
  write("write nothing", { pullRequests: [] }),
  write("write too many", { pullRequests: Array.from({ length: 21 }, (_, at) => url(at + 1)) }),
  write("write without the capability", { pullRequests: [url(7)] }, "bare"),
  write("write from a project with no remote", { pullRequests: [url(7), { number: 7 }] }, "other"),
  write("write from outside", { pullRequests: [url(7)] }, "outside"),
  read("read a guide", url(7)),
  read("read a guide the head has moved past", url(8)),
  read("read a failed run", { number: 9 }),
  read("read what the service refuses", url(11)),
  read("read what names nothing", { repository: "acme/app" }),
  read("read what no project holds", url(10, "Other/Thing")),
  read("read what a host refuses there", url(11, "Other/Thing")),
  read("read through the caller's project", url(7, "Other/Thing")),
  read("read without the capability", url(7), "bare"),
  read("read from outside with no project", url(7, "Other/Thing"), "outside"),
  read("read from outside", url(7), "outside"),
];

it.live(
  "talia: review guide tools",
  () =>
    Effect.gen(function* () {
      const threadShell = (threadId: any) => Effect.succeed(liveShell(threadId));
      const mocked = yield* Layer.build(toolHandlerServices);
      const own = yield* Layer.build(
        Layer.mergeAll(
          Layer.mock(OrchestratorV2)({ getThreadShell: threadShell }),
          Layer.mock(ProjectService)({
            getById: (id) => Effect.succeed(Option.fromUndefinedOr(projects.find((p) => p.id === id) as never)),
            getShell: (id) => Effect.succeed(Option.fromUndefinedOr(projects.find((p) => p.id === id) as never)),
            listShells: () => Effect.succeed(projects as never),
          }),
          Layer.mock(PullRequestService)({
            servesProject: (projectId) => Effect.succeed(projectId !== noForgeProject),
            addressedProject: (projectId: ProjectId) =>
              Effect.succeed(projects.find((p) => p.id === projectId) as never),
          }),
          Layer.mock(PullRequestReviewGuideService)({
            generate: (reference) => answered("generate", reference),
            get: (reference) => answered("get", reference),
          }),
        ),
      );
      const context = Context.merge(mocked, own);

      const registry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
        resolve: (presented) =>
          Effect.succeed(
            Object.entries(scopes).find(([name]) => tokenOf(name as never) === presented)?.[1] as never,
          ),
      });
      const server = McpHttpServer.layer.pipe(
        Layer.provide(registry),
        Layer.provide(layerOutsideClients),
        Layer.provide(Layer.succeedContext(context)),
      );
      yield* HttpRouter.serve(server, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);

      const http = yield* HttpClient.HttpClient;
      let nextId = 1;
      const post = (token: string, body: unknown, session?: string) =>
        http.post("/mcp", {
          headers: {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${token}`,
            ...(session === undefined ? {} : { "mcp-session-id": session }),
          },
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
      const recorded: Array<unknown> = [];
      for (const given of calls) {
        const token =
          given.caller === "outside" ? tokenOf("outside-client") : tokenOf(given.caller as never);
        const opened = yield* post(token, {
          jsonrpc: "2.0",
          id: nextId++,
          method: "initialize",
          params: {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo: { name: "talia-recorder", version: "1.0.0" },
          },
        });
        asked.length = 0;
        const answer = yield* post(
          token,
          {
            jsonrpc: "2.0",
            id: nextId++,
            method: "tools/call",
            params: { name: given.tool, arguments: given.arguments },
          },
          opened.headers["mcp-session-id"],
        );
        const parsed = parseBody(answer.headers["content-type"], yield* answer.text);
        const body = parsed.value as { readonly result?: unknown; readonly error?: unknown };
        recorded.push({
          ...given,
          ...(body.error === undefined ? { result: body.result } : { error: body.error }),
          asked: [...asked],
        });
      }
      writeJson("wire/guide-tools.json", {
        ...header(),
        projects,
        answers,
        calls: recorded,
      });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
