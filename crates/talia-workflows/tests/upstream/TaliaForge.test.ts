// Records what upstream's `WorkflowForge` asks of its issue and pull request services for each
// call a workflow file makes, and what the step then has touched, for `src/forge.rs`; and what
// each subject is kept as, for `src/references.rs`. Nothing reaches a tracker or a host: both
// services are written here. See `record.sh`.
import { it } from "@effect/vitest";
import {
  IssueOperationError,
  IssueUnavailableError,
  PullRequestOperationError,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as NodeFS from "node:fs";

import * as IssueService from "../issue/IssueService.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as PullRequestService from "../pullRequest/PullRequestService.ts";
import * as RunReferences from "./runReferences.ts";
import * as WorkflowForge from "./WorkflowForge.ts";
import { text } from "./workflow.ts";

const found = {
  projectId: "p",
  tracker: "github",
  host: "github.com",
  scope: "acme/app",
  key: "1",
};
const row = { ...found, title: "Broken", url: "https://github.com/acme/app/issues/1" };
const change = { projectId: "p", host: "github.com", repository: "acme/app", number: 7 };
const changeUrl = { project: "p", url: "https://GitHub.com/Acme/App/pull/7/files" };
const issueUrl = { project: "p", url: "https://github.com/acme/app/issues/1" };

const cases: ReadonlyArray<readonly [string, Record<string, unknown>]> = [
  ["issues.list", { query: { project: "p", labels: ["bug"] } }],
  [
    "issues.list",
    {
      query: { project: "p", state: "all", query: "x", assignee: "me", sort: "created", limit: 5 },
    },
  ],
  ["issues.read", { address: row }],
  ["issues.read", { address: issueUrl }],
  ["issues.read", { address: { ...row, key: "404" } }],
  ["issues.read", { address: { ...row, key: "401" } }],
  ["issues.list", { query: { project: "p", labels: ["none"] } }],
  ["pullRequests.list", { query: { project: "p", query: "none" } }],
  ["issues.comment", { address: issueUrl, body: "hi" }],
  ["issues.setState", { address: row, state: "closed" }],
  ["issues.setState", { address: row, state: "refused" }],
  ["issues.create", { input: { project: "p", title: "Next" } }],
  [
    "issues.create",
    { input: { project: "p", title: "N", body: "b", labels: ["l"], assignees: ["a"] } },
  ],
  ["pullRequests.list", { query: { project: "p" } }],
  ["pullRequests.list", { query: { project: "p", state: "merged", query: "y", limit: 3 } }],
  ["pullRequests.read", { address: change }],
  ["pullRequests.read", { address: changeUrl }],
  ["pullRequests.read", { address: { project: "p", url: "https://example.test/nothing" } }],
  ["pullRequests.comment", { address: changeUrl, body: "c" }],
  ["pullRequests.act", { address: change, action: "merge", mergeMethod: "squash" }],
  ["pullRequests.act", { address: changeUrl, action: "ready" }],
  ["pullRequests.act", { address: { ...change, number: 13 }, action: "close" }],
];

const calls: Array<readonly [string, unknown]> = [];
const answer = (method: string, input: unknown, value: unknown, refused?: unknown) => {
  calls.push([method, input]);
  return refused === undefined
    ? Effect.succeed(value as never)
    : Effect.fail(refused as never);
};
const issueRefused = (operation: string) =>
  new IssueOperationError({ operation, detail: "refused" });
const unread = { projectId: "p", projectTitle: "App", message: "app could not be read." };

const issues = Layer.succeed(IssueService.IssueService, {
  list: (input: { labels?: ReadonlyArray<string> }) =>
    answer(
      "list",
      input,
      input.labels?.[0] === "none"
        ? { entries: [], errors: [unread] }
        : { entries: [found], errors: [] },
    ),
  detail: (input: { key: string }) =>
    answer(
      "detail",
      input,
      { title: "Broken", url: row.url, state: { category: "open" } },
      input.key === "404"
        ? issueRefused("detail")
        : input.key === "401"
          ? new IssueUnavailableError({ reason: "unauthenticated" })
          : undefined,
    ),
  comment: (input: unknown) => answer("comment", input, {}),
  setState: (input: { state: string }) =>
    answer(
      "setState",
      input,
      {},
      input.state === "refused" ? issueRefused("setState") : undefined,
    ),
  create: (input: unknown) =>
    answer("create", input, { key: "2", url: "https://github.com/acme/app/issues/2" }),
  projectScope: (projectId: string) =>
    answer("projectScope", { projectId }, {
      projectId,
      tracker: "github",
      host: "github.com",
      scope: "acme/app",
    }),
  resolveUrl: (url: string, preferredProjectId: string) =>
    answer("resolveUrl", { url, preferredProjectId }, found),
} as never);

const pullRequests = Layer.succeed(PullRequestService.PullRequestService, {
  list: (input: { query?: string }) =>
    answer(
      "list",
      input,
      input.query === "none"
        ? { entries: [], errors: [unread], nextCursors: {} }
        : { entries: [change], errors: [], nextCursors: {} },
    ),
  detail: (input: unknown) =>
    answer("detail", input, {
      state: "open",
      mergeability: "mergeable",
      url: "https://github.com/acme/app/pull/7",
      checks: [],
    }),
  comment: (input: unknown) => answer("comment", input, {}),
  runAction: (input: { number: number }) =>
    answer(
      "runAction",
      input,
      {},
      input.number === 13
        ? new PullRequestOperationError({ operation: "runAction", detail: "refused" })
        : undefined,
    ),
} as never);

const projects = Layer.succeed(ProjectService.ProjectService, {
  getByWorkspaceRoot: () => Effect.succeed(Option.none()),
} as never);

it.effect("records what a workflow's forge calls ask", () =>
  Effect.gen(function* () {
    const forge = yield* WorkflowForge.WorkflowForge;
    const run = (name: string, args: Record<string, any>) => {
      const [source, method] = name.split(".") as ["issues" | "pullRequests", string];
      const calling = forge[source] as Record<string, (...given: Array<unknown>) => any>;
      const given =
        method === "list"
          ? [args.query]
          : method === "create"
            ? [args.input]
            : method === "comment"
              ? [args.address, args.body]
              : method === "setState"
                ? [args.address, args.state]
                : method === "act"
                  ? [
                      args.address,
                      args.action,
                      args.mergeMethod === undefined
                        ? undefined
                        : { mergeMethod: args.mergeMethod },
                    ]
                  : [args.address];
      return calling[method]!(...given) as Effect.Effect<unknown, { message: string }>;
    };
    const recorded = [];
    for (const [name, args] of cases) {
      calls.length = 0;
      let touched: unknown;
      const problem = yield* run(name, args).pipe(
        Effect.as(undefined),
        Effect.catch((error) => Effect.succeed(text(error))),
        Effect.provideService(RunReferences.StepReferences, {
          note: (reference) => Effect.sync(() => void (touched = reference)),
        }),
      );
      recorded.push({
        name,
        args,
        calls: [...calls],
        ...(problem === undefined ? {} : { problem }),
        ...(touched === undefined ? {} : { touched }),
      });
    }
    NodeFS.writeFileSync(process.env.TALIA_DUMP!, `${JSON.stringify(recorded, null, 1)}\n`);
  }).pipe(
    Effect.provide(WorkflowForge.layer.pipe(Layer.provide(Layer.mergeAll(issues, pullRequests, projects)))),
  ),
);

const subjects: ReadonlyArray<unknown> = [
  "https://github.com/acme/app/pull/7",
  row,
  { ...row, scope: " Acme/App ", key: " 1 ", title: " ", url: 5 },
  { ...found, tracker: "linear", host: "linear.app", scope: "ENG", key: "ENG-4" },
  { ...found, tracker: "GitHub" },
  { projectId: "p", tracker: "github", scope: "acme/app", key: "1" },
  change,
  { ...change, host: "GitHub.com", repository: "Acme/App.git", title: "Fix" },
  { ...change, host: "forge.test", url: "https://forge.test:8443/acme/app/pull/7" },
  { ...change, number: 1.5 },
  { ...change, number: "7" },
  { ...change, number: 0 },
  { ...change, host: " " },
  { threadId: "t-1" },
  { threadId: "" },
  { threadId: 5 },
  {},
];

it.effect("records what each subject is kept as", () =>
  Effect.sync(() => {
    const recorded = subjects.map((given) => {
      try {
        const kept = WorkflowForge.subjectReference("subject", given as never);
        return { given, kept };
      } catch (error) {
        return { given, problem: (error as Error).message };
      }
    });
    NodeFS.writeFileSync(process.env.TALIA_SUBJECTS!, `${JSON.stringify(recorded, null, 1)}\n`);
  }),
);

const link = (number: number, more: Record<string, unknown>) => ({
  host: "github.com",
  repository: "acme/app",
  number,
  url: `https://github.com/acme/app/pull/${number}`,
  source: "agent",
  linkedAt: "2026-01-02T00:00:00.000Z",
  snapshot: null,
  ...more,
});
const snapshot = {
  state: "merged",
  title: "Fix it",
  headBranch: "fix",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-01-02T00:00:00.000Z",
  syncedAt: "2026-01-02T00:00:00.000Z",
};

it.effect("records what an agent's linked pull requests are kept as", () =>
  Effect.sync(() => {
    const thread = {
      projectId: "p",
      pullRequests: [
        link(1, {}),
        link(2, { snapshot, source: "created" }),
        link(3, { linkedAt: "2025-12-31T00:00:00.000Z" }),
        link(4, { source: "stack-dismissed" }),
      ],
    };
    const since = Date.parse("2026-01-01T00:00:00.000Z");
    const kept = WorkflowForge.linkedPullRequestReferences(thread as never, since);
    NodeFS.writeFileSync(
      process.env.TALIA_LINKED!,
      `${JSON.stringify({ thread, since, kept }, null, 1)}\n`,
    );
  }),
);
