// Queued wakes about watched pull requests.
import { below, chance, encode, many, pick } from "../harness.mjs";
import { orchestrator as o } from "../modules.mjs";
import { decodeRecords, emptyThread, messageJson, runJson, threadJson, times } from "../scenarios.mjs";

const hosts = ["github.com", "github.com", "GitHub.com "];
const repositories = ["acme/app", "acme/app", "Acme/App", "acme/lib"];
const shas = ["aaa", "bbb"];
const starts = [times[1], times[2]];
const key = () => ({ host: pick(hosts).trim(), repository: pick(repositories), number: 1 + below(2) });

const watch = () => ({
  startedAt: pick(starts),
  headSha: pick([...shas, null]),
  failedChecks: [],
  passed: false,
  passedChecks: [],
  remarksThrough: times[0],
  remarkIds: [],
  conflicting: false,
  wakes: 0,
  ...(chance(0.2) ? { checksPending: chance(0.5) } : {}),
});

const link = () => ({
  ...key(),
  url: "https://github.com/acme/app/pull/1",
  source: pick(["manual", "agent", "created", "stack-dismissed"]),
  linkedAt: times[0],
  snapshot: chance(0.5)
    ? {
        state: pick(["open", "open", "closed", "merged"]),
        title: "A change",
        headBranch: "feature",
        baseBranch: "main",
        isDraft: false,
        updatedAt: null,
        syncedAt: pick(times),
      }
    : null,
  stack: null,
  ...(chance(0.75) ? { watch: watch() } : {}),
  ...(chance(0.3) ? { endedWatch: watch() } : {}),
});

const closing =
  "\n\nLook into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and T3 Code wakes you on the next change. When you hand the work back to the user, call unwatch_pull_request first so the thread returns to their inbox.";

const section = () => ({
  text: pick(["Checks passed.", "A comment."]) + (chance(0.4) ? closing : ""),
  outcome: pick(["completed", "completed", "failed", "updated"]),
  summary: pick(["passed", "failed", "commented"]),
});

const stamp = () => ({
  ...key(),
  watchStartedAt: pick(starts),
  headSha: pick([...shas, null]),
  ...(chance(0.3) ? { watchEnded: chance(0.8) } : {}),
  ...(chance(0.9) ? { section: section() } : {}),
});

function wakeMessage(index) {
  const [first, ...rest] = many(1, 3, stamp);
  return messageJson(index, {
    createdBy: "agent",
    creationSource: "server",
    notification: {
      source: chance(0.9)
        ? { kind: "monitor", pullRequest: first, ...(rest.length ? { otherPullRequests: rest } : {}) }
        : { kind: "monitor" },
      outcome: "updated",
      summary: "PR news",
      ...(chance(0.2) ? { detail: "more" } : {}),
    },
  });
}

function wakeThread() {
  const runs = many(1, 3, (index) => runJson(index, { status: "queued" }));
  return {
    ...emptyThread(),
    thread: threadJson(
      chance(0.85)
        ? { pullRequests: many(0, 3, link) }
        : {
            linkedPullRequest: {
              projectId: "project-1",
              repository: pick(repositories),
              number: 1 + below(2),
              url: pick(["https://github.com/acme/app/pull/1", "not a url"]),
            },
          },
    ),
    runs,
    messages: runs.map((run, index) => ({ ...wakeMessage(index), id: run.userMessageId })),
  };
}

export default (g) => {
  for (let count = 0; count < 150; count++) {
    const json = wakeThread();
    const r = decodeRecords(json);
    const index = g.thread(json);
    g.add("is_stale_pull_request_watch_wake", index, {},
      r.runs.map((run) => o.isStalePullRequestWatchWake(r, run)));
    g.add("pull_request_watch_wake_awaits_read", index, {},
      r.runs.map((run) => o.pullRequestWatchWakeAwaitsRead(r, run)));
    g.add("current_pull_request_watch_wake", index, {},
      r.runs.map((run) => {
        const message = o.currentPullRequestWatchWake(r, run);
        return message === undefined ? null : encode("OrchestrationV2ConversationMessage", message);
      }));
  }
};
