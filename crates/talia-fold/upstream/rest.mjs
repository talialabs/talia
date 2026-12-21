// The events an ordinary conversation does not write: delegated tasks, plans,
// checkpoints, context transfers, and the events that name only what changes.
import {
  DRIVER,
  INSTANCE,
  at,
  eventsOf,
  run,
  scenario,
  thread,
} from "./builders.mjs";

const inRun = { runId: "run:1", nodeId: "node:run:1" };

const subagent = (threadId, id, over = {}) => ({
  id,
  threadId,
  runId: "run:1",
  parentNodeId: "node:run:1",
  origin: "app_owned",
  createdBy: "agent",
  driver: DRIVER,
  providerInstanceId: INSTANCE,
  providerThreadId: null,
  childThreadId: null,
  nativeTaskRef: null,
  prompt: "Look into it",
  title: null,
  model: null,
  status: "running",
  result: null,
  startedAt: at(1),
  completedAt: null,
  updatedAt: at(1),
  ...over,
});

const work = () =>
  scenario("work", ({ event, write }) => {
    const T = "thread:1";
    write([event("thread.created", T, 0, thread(T))]);
    write([event("run.created", T, 1, run(T, "run:1", { status: "running" }))]);

    const delivery = { state: "pending", observedByRunId: null };
    const task = (second, over) =>
      event("subagent.updated", T, second, subagent(T, "node:task:1", over), inRun);
    write([task(2, {})]);
    write([task(3, { completionDelivery: delivery, updatedAt: at(3) })]);
    write([
      task(4, {
        status: "completed",
        result: "Done",
        childThreadId: "thread:child",
        completedAt: at(4),
        updatedAt: at(4),
      }),
    ]);
    write([
      task(5, {
        status: "completed",
        completionDelivery: { state: "delivered", observedByRunId: "run:1" },
        updatedAt: at(5),
      }),
    ]);
    write([
      event(
        "subagent.updated",
        T,
        6,
        subagent(T, "node:task:2", { origin: "provider_native", runId: null }),
      ),
    ]);

    const plan = (second, over) =>
      event(
        "plan.updated",
        T,
        second,
        { threadId: T, runId: "run:1", nodeId: "node:run:1", status: "active", ...over },
        inRun,
      );
    const step = { id: "1", text: "First", status: "pending" };
    write([plan(7, { id: "plan:1", kind: "todo_list", steps: [step] })]);
    write([
      plan(8, {
        id: "plan:1",
        kind: "todo_list",
        status: "completed",
        steps: [{ ...step, status: "completed" }],
        explanation: "why",
      }),
    ]);
    write([plan(9, { id: "plan:2", kind: "proposed_plan", markdown: "# Plan" })]);

    const checkpoint = (second, over) =>
      event(
        "checkpoint.captured",
        T,
        second,
        {
          id: "checkpoint:1",
          threadId: T,
          scopeId: "scope:1",
          runId: "run:1",
          nodeId: "node:run:1",
          parentCheckpointId: null,
          ordinalWithinScope: 0,
          appRunOrdinal: 1,
          ref: "refs/t3/checkpoints/1",
          status: "ready",
          files: [],
          capturedAt: at(second),
          ...over,
        },
        inRun,
      );
    write([checkpoint(10, {})]);
    write([
      checkpoint(11, {
        status: "stale",
        appRunOrdinal: null,
        files: [{ path: " a b ", kind: "modified", additions: 1, deletions: 2 }],
      }),
    ]);
    write([
      event("checkpoint.rollback-requested", T, 12, {
        scopeId: "scope:1",
        checkpointId: "checkpoint:1",
        requestedAt: at(12),
      }),
    ]);

    const handoff = (second, over) =>
      event("context-handoff.updated", T, second, {
        id: "handoff:1",
        threadId: T,
        targetRunId: "run:1",
        fromProviderThreadIds: ["provider-thread:0"],
        toProviderThreadId: "provider-thread:1",
        coveredRunOrdinals: { from: 1, to: 1 },
        strategy: "delta_since_target_last_seen",
        status: "pending",
        summaryMessageId: null,
        summaryText: "",
        createdByProviderInstanceId: null,
        createdAt: at(13),
        updatedAt: at(second),
        ...over,
      });
    write([handoff(13, {})]);
    write([handoff(14, { status: "ready", summaryText: "So far" })]);

    const transfer = (type, second, over) =>
      event(type, T, second, {
        id: "transfer:1",
        type: "fork",
        sourceThreadId: T,
        targetThreadId: "thread:child",
        sourcePoint: { threadId: T, runId: "run:1" },
        basePoint: null,
        sourceProviderInstanceId: INSTANCE,
        targetProviderInstanceId: null,
        targetRunId: null,
        status: "pending",
        resolution: null,
        createdBy: "user",
        error: null,
        createdAt: at(15),
        updatedAt: at(second),
        consumedAt: null,
        ...over,
      });
    write([transfer("context-transfer.created", 15, {})]);
    write([
      transfer("context-transfer.updated", 16, {
        status: "consumed",
        targetRunId: "run:2",
        consumedAt: at(16),
      }),
    ]);

    // Only one field of the run changes; a later lifecycle write keeps it.
    write([
      event("run.background-work-cancelled", T, 17, {
        runId: "run:1",
        restartCancelledBackgroundWork: [
          { kind: "monitor", label: "watch 世界", id: "task:1", awaited: true },
        ],
      }),
    ]);
    write([
      event("run.output-submitted", T, 18, {
        runId: "run:1",
        output: { value: { list: [1.5, true, null], text: "x" }, submittedAt: at(18) },
      }),
    ]);
    write([event("run.updated", T, 19, run(T, "run:1", { status: "completed" }))]);
    write(
      [
        event("run.output-submitted", T, 20, {
          runId: "run:1",
          output: { value: false, submittedAt: at(20) },
        }),
        event("run.background-work-cancelled", T, 20, {
          runId: "run:1",
          restartCancelledBackgroundWork: [],
        }),
      ],
    );
    // A run of another thread is left alone.
    write([
      event("run.output-submitted", "thread:other", 21, {
        runId: "run:1",
        output: { value: "not this thread's", submittedAt: at(21) },
      }),
    ]);
    write([
      event(
        "plan.updated",
        T,
        22,
        {
          id: "plan:2",
          threadId: T,
          runId: null,
          nodeId: "node:run:1",
          status: "superseded",
          kind: "proposed_plan",
          markdown: "# Plan",
        },
        { cleanup: true },
      ),
    ]);
  });

const link = (over) => ({
  host: "github.com",
  repository: "owner/repo",
  number: 1,
  url: "https://github.com/owner/repo/pull/1",
  source: "manual",
  linkedAt: at(1),
  snapshot: null,
  stack: null,
  ...over,
});

/** Threads that hold `held` get `update`; upstream says which links survive. */
const LINK_CASES = [
  // The same pull request, in another spelling.
  [[link()], link({ host: "GitHub.com", repository: "Owner/Repo", source: "agent" })],
  // Two links of one pull request become one; another stays.
  [
    [link(), link({ number: 2 }), link({ repository: "OWNER/repo" })],
    link({ source: "created" }),
  ],
  // Not linked: nothing is added.
  [[link({ number: 2 })], link()],
  // Escapes in a path name the same repository.
  [
    [link({ repository: "a%20%28b%29/c%C3%84", url: "https://example.com/x" })],
    link({ repository: "a (b)/cä", url: "https://example.com/y" }),
  ],
  [
    [link({ repository: "100%/x", url: "https://example.com/x" })],
    link({ repository: "100%/X", url: "https://example.com/y" }),
  ],
  // A Forgejo server's port is part of its name.
  [
    [link({ host: "git.example.com", url: "https://git.example.com:3000/owner/repo/pulls/1" })],
    link({ host: "git.example.com:3000", url: "https://git.example.com:3000/x" }),
  ],
  [
    [link({ host: "git.example.com", url: "https://git.example.com:443/owner/repo/pulls/1" })],
    link({ host: "git.example.com", url: "https://git.example.com/x" }),
  ],
  [
    [link({ host: "git.example.com", url: "https://git.example.com:3000/group/sub/repo/pulls/1" })],
    link({
      host: "git.example.com:3000",
      repository: "owner/repo",
      url: "https://git.example.com:3000/x",
    }),
  ],
  // Forges with more than one spelling of a repository.
  [
    [link({ host: "altssh.gitlab.com", url: "https://example.com/x" })],
    link({ host: "gitlab.com", url: "https://gitlab.com/owner/repo/-/merge_requests/1" }),
  ],
  [
    [link({ host: "ssh.bitbucket.org", url: "https://example.com/x" })],
    link({ host: "bitbucket.org", url: "https://bitbucket.org/owner/repo/pull-requests/1" }),
  ],
  [
    [link({ host: "ssh.dev.azure.com", repository: "v3/org/project/repo" })],
    link({ host: "dev.azure.com", repository: "org/project/_git/repo" }),
  ],
  [
    [link({ host: "org.visualstudio.com", repository: "DefaultCollection/_git/repo" })],
    link({ host: "dev.azure.com", repository: "org/repo/_git/repo" }),
  ],
  [
    [
      link({
        host: "dev.azure.com",
        repository: "org/project/_git/repo",
        url: "https://dev.azure.com:8443/org/project/_git/repo/pullrequest/1",
      }),
    ],
    link({ host: "dev.azure.com", repository: "org/project/_git/repo" }),
  ],
  [
    [link({ host: "source.tanstack.com", repository: "@TanStack/router.private" })],
    link({
      host: "source.tanstack.com",
      repository: "tanstack/router",
      url: "https://source.tanstack.com/@TanStack/router/pull/1",
    }),
  ],
];

const linked = (url, over = {}) => ({
  projectId: "project:1",
  repository: "Owner/Repo",
  number: 1,
  url,
  ...over,
});

/** The one link an older payload stored, read as a list. */
const LEGACY_CASES = [
  linked("https://github.com/owner/repo/pull/1"),
  linked("https://github.example.com/other/name/pull/1"),
  linked("https://github.com/owner/repo/pull/2"),
  linked("https://cursor.com/codebase/Owner/Other/pull/1"),
  linked("https://git.example.com:3000/a/b/pulls/1"),
  linked("https://altssh.gitlab.com/a/b/-/merge_requests/1"),
  linked("https://git.cafe/a/b/pulls/1"),
  linked("https://source.tanstack.com/@A/B/pull/1"),
  linked("https://org.visualstudio.com/p/_git/r/pullrequest/1"),
  linked("https://bitbucket.example.com/a/b/pull-requests/1"),
  linked("ssh://git.example.com/a/b"),
  linked("not a url"),
];

const named = () =>
  scenario("named-changes", ({ event, write }) => {
    const T = "thread:1";
    const update = (threadId, second, payload) =>
      event("thread.pull-request-link-updated", threadId, second, payload);
    write([event("thread.created", T, 0, thread(T))]);
    LINK_CASES.forEach(([held, next], index) => {
      const id = `thread:link:${index}`;
      write([event("thread.created", id, 1, thread(id, { pullRequests: held }))]);
      write([update(id, 2, next)]);
    });
    LEGACY_CASES.forEach((old, index) => {
      const id = `thread:legacy:${index}`;
      write([event("thread.created", id, 3, thread(id, { linkedPullRequest: old }))]);
      // Matching nothing, the update shows what the old link reads as.
      write([update(id, 4, link({ number: 99 }))]);
    });
    write([
      event(
        "thread.created",
        "thread:none",
        5,
        thread("thread:none", { linkedPullRequest: null }),
      ),
    ]);
    write([update("thread:none", 6, link())]);

    const visit = (second, payload) =>
      event("thread.visit-recorded", T, second, payload);
    const opens = { openedAt: 1000, score: 1.5, picks: [{ query: "th", at: 1000 }] };
    write([visit(7, { lastVisitedAt: at(7), opens })]);
    write([visit(8, { lastVisitedAt: at(8) })]);
    write([visit(9, { lastVisitedAt: null, opens: null })]);
  });

export const restScenarios = () => [work(), named()];
