// What a person does on a GitLab: what `pullRequests.*` then asks `glab`, in
// which order and with which body, and what it answers; and what is kept of
// the files ticked as viewed. Projects and answers are invented.

import { Effect } from "./harness.mjs";
import { writeExpected } from "./lib.mjs";
import { answer, author, OPEN, PATH, request, serve } from "./gitlab_fake.mjs";

const head = "b".repeat(40);
const base = "a".repeat(40);
const note = (id, body) => ({ id, body, author, system: false, created_at: "2026-01-01T12:00:00.000Z", updated_at: "2026-01-01T12:00:00.000Z" });
const job = (id, over = {}) => ({
  id,
  name: `job-${id}`,
  stage: "test",
  status: "failed",
  web_url: `https://gitlab.com/acme/group/app/-/jobs/${id}`,
  allow_failure: false,
  pipeline: { id: 77, project_id: 7 },
  ...over,
});
const pipeline = { id: 77, iid: 3, project_id: 7, status: "failed", sha: head, web_url: "https://gitlab.com/acme/group/app/-/pipelines/77" };
const DIFF = [
  { old_path: "src/a.ts", new_path: "src/a.ts", diff: "@@ -1,3 +1,3 @@\n keep\n-one\n+two\n last\n", new_file: false, renamed_file: false, deleted_file: false },
  { old_path: "src/b.ts", new_path: "src/c.ts", diff: "@@ -4 +4 @@\n-x\n+y\n", new_file: false, renamed_file: true, deleted_file: false },
];
const method = (args) => args[args.indexOf("--method") + 1] ?? "GET";

/** The stand-in of one case: `over(path, verb, args, stdin)` first. */
const standIn = (over = () => undefined) => (args, stdin) => {
  const verb = args.includes("--method") ? method(args) : "GET";
  const path = args[0] === "api" ? args[1] : undefined;
  const said = over(path, verb, args, stdin);
  if (said !== undefined) return said;
  if (args[0] === "mr") return "";
  if (path === "graphql") {
    const { query, variables } = JSON.parse(stdin);
    if (query.startsWith("mutation")) {
      return { data: { mergeRequestReviewerRereview: { errors: [] }, mergeRequestRequestChanges: { errors: [] }, mergeRequestSetReviewers: { errors: [] } } };
    }
    if (query.includes("removeSourceBranch")) {
      return { data: { project: { mergeRequest: { state: "merged", sourceBranch: "feature/4", diffHeadSha: head, sourceProject: { fullPath: "acme/group/app" }, userPermissions: { removeSourceBranch: true } } } } };
    }
    if (query.includes("blobs(")) {
      return { data: { project: { repository: { blobs: { nodes: variables.paths.filter((p) => p !== "gone.ts").map((p) => ({ path: p, oid: `oid-of-${p}` })) } } } } };
    }
    if (query.includes("defaultMergeCommitMessage") || query.includes("defaultSquashCommitMessage")) {
      return { data: { project: { mergeRequest: { defaultMergeCommitMessage: "Merge it\n\nCo-Authored-By: Claude <noreply@anthropic.com>", defaultSquashCommitMessage: "Squash it" } } } };
    }
    return answer(args, stdin);
  }
  if (verb === "GET") {
    if (path.startsWith(`${PATH}/repository/branches/`)) return { name: "feature/4", default: false, protected: false, commit: { id: head, authored_date: "2026-01-02T00:00:00.000+02:00" } };
    if (path.startsWith(`${PATH}/labels/bug`)) return { id: 1, name: "bug", color: "#d73a4a" };
    if (path.startsWith(`${PATH}/labels/nope`)) return { fail: "not-found" };
    if (path.startsWith(`${PATH}/labels?`)) return [{ id: 1, name: "bug", color: "#d73a4a", description: "" }, { id: 2, name: "docs", color: "#0075ca", description: "Words" }];
    if (path.startsWith(`${PATH}/users?`) || path.startsWith(`${PATH}/members`)) return [author, { id: 1, username: "octo", name: "Octo", avatar_url: "" }];
    if (/award_emoji\?per_page=100&page=1$/.test(path)) return [{ id: 5, name: "thumbsup", user: { username: "octo" } }];
    if (/award_emoji\?/.test(path)) return [];
    if (path.startsWith(`${PATH}/merge_requests/4/diffs`)) return DIFF;
    if (/\/jobs\/\d+\/trace$/.test(path)) return { line: "the log" };
    if (/\/jobs\/(\d+)$/.test(path)) return job(Number(/(\d+)$/.exec(path)[1]));
    if (/\/pipelines\/77\/jobs/.test(path)) return path.includes("page=1") || !path.includes("page=") ? [job(11), job(12, { status: "success" })] : [];
    if (/\/pipelines\/77\/bridges/.test(path)) return [];
    if (/\/pipelines\/77$/.test(path)) return pipeline;
    return answer(args, stdin);
  }
  if (path.endsWith("/discussions")) return { id: "d9", notes: [note(10, "A line comment.")] };
  if (/\/notes$|\/discussions\/[^/]+\/notes$/.test(path)) return note(9, "Said.");
  return { id: 1 };
};

const reference = { provider: "gitlab", host: "gitlab.com", projectId: "app", repository: "acme/group/app", number: 4 };
const on = (method, extra, over) => ({ method, input: { ...reference, ...extra }, over });
const merged = (path, verb) => (verb === "GET" && path?.startsWith(`${PATH}/merge_requests/4`) && !/\/4\//.test(path) ? request(4, { state: "merged", merged_at: "2026-01-03T00:00:00.000Z", merge_commit_sha: "c".repeat(40), changes_count: "1" }) : undefined);
const draft = (path, verb) => (verb === "GET" && path === `${PATH}/merge_requests/4` ? request(4, { draft: true, title: "Draft: Change 4", changes_count: "1" }) : undefined);
const closed = (path, verb) => (verb === "GET" && path === `${PATH}/merge_requests/4` ? request(4, { state: "closed", changes_count: "1" }) : undefined);
const reader = (level) => (path, verb, args, stdin) => {
  if (path === "graphql" && JSON.parse(stdin).query.includes("userPermissions")) {
    return { data: { project: { mergeRequest: { userPermissions: { adminMergeRequest: false }, labels: { nodes: [] } } } } };
  }
  if (verb === "GET" && path?.split("?")[0] === PATH) return { id: 7, path_with_namespace: "acme/group/app", default_branch: "main", merge_method: "merge", permissions: { project_access: { access_level: level } } };
  return undefined;
};
const fails = (part, verb) => (path, asked) => (asked === verb && path?.includes(part) ? { fail: true } : undefined);

const CASES = [
  { name: "a comment", ...on("comment", { body: "Looks good.\nShip it." }) },
  { name: "a comment the host refuses", ...on("comment", { body: "No." }, fails("/notes", "POST")) },
  { name: "a reply in a thread", ...on("replyToThread", { threadId: "d1", body: "Agreed." }) },
  { name: "a thread resolved", ...on("setThreadResolution", { threadId: "d1", resolved: true }) },
  { name: "a thread opened again", ...on("setThreadResolution", { threadId: "d1", resolved: false }) },
  { name: "a reaction", ...on("setReaction", { content: "thumbs-up", reacted: true }) },
  { name: "a reaction on a comment", ...on("setReaction", { subjectId: "9", content: "rocket", reacted: true }) },
  { name: "a reaction taken back", ...on("setReaction", { content: "thumbs-up", reacted: false }) },
  { name: "a comment rewritten", ...on("updateComment", { commentId: "9", kind: "issue-comment", body: "Better." }) },
  { name: "a new title and body", ...on("update", { title: "A new title", body: "" }) },
  { name: "maintainers may push", ...on("update", { maintainerCanModify: true }) },
  { name: "a new title of a draft", ...on("update", { title: "Another" }, draft) },
  { name: "an approval", ...on("submitReview", { verdict: "approve", body: "", comments: [], expectedHeadSha: head }) },
  {
    name: "a review of lines",
    ...on("submitReview", {
      verdict: "comment",
      body: "Two things.",
      comments: [
        { path: "src/a.ts", position: { kind: "added", newLine: 2 }, body: "This one." },
        { path: "src/a.ts", position: { kind: "context", oldLine: 3, newLine: 3, side: "right" }, startPosition: { kind: "deleted", oldLine: 2 }, body: "These." },
        { path: "src/c.ts", oldPath: "src/b.ts", position: { kind: "deleted", oldLine: 4 }, body: "Gone." },
      ],
    }),
  },
  { name: "changes asked for", ...on("submitReview", { verdict: "request-changes", body: "Please.", comments: [] }) },
  { name: "merged", ...on("runAction", { action: "merge" }) },
  { name: "squashed", ...on("runAction", { action: "merge", mergeMethod: "squash" }) },
  { name: "rebased and merged", ...on("runAction", { action: "merge", mergeMethod: "rebase" }) },
  { name: "merged at a commit", ...on("runAction", { action: "merge", expectedHeadSha: head }) },
  { name: "merged without the agent's credit", ...on("runAction", { action: "merge", removeAgentCredits: true }) },
  { name: "to be merged when it can", ...on("runAction", { action: "enable-auto-merge", mergeMethod: "squash" }) },
  { name: "no longer to be merged", ...on("runAction", { action: "disable-auto-merge" }) },
  { name: "ready for review", ...on("runAction", { action: "ready" }, draft) },
  { name: "a draft again", ...on("runAction", { action: "draft" }) },
  { name: "closed", ...on("runAction", { action: "close" }) },
  { name: "reopened", ...on("runAction", { action: "reopen" }, closed) },
  { name: "rebased", ...on("runAction", { action: "update-branch", updateMethod: "rebase" }) },
  { name: "reverted", ...on("runAction", { action: "revert" }, merged) },
  { name: "its branch deleted", ...on("runAction", { action: "delete-branch" }, merged) },
  { name: "its branch deleted after it moved", ...on("runAction", { action: "delete-branch" }, (path, verb) => (verb === "GET" && path?.includes("/repository/branches/") ? { name: "feature/4", default: false, protected: false, commit: { id: base } } : merged(path, verb))) },
  { name: "a merge the host refuses", ...on("runAction", { action: "merge" }, (path, verb, args) => (args[0] === "mr" ? { fail: true } : undefined)) },
  { name: "a merge by a reader", ...on("runAction", { action: "merge" }, reader(10)) },
  { name: "a label change by a reader", ...on("setLabels", { labels: ["bug"], applied: true }, reader(10)) },
  { name: "the labels to choose from", ...on("labelCandidates", {}) },
  { name: "a label put on", ...on("setLabels", { labels: ["bug"], applied: true }) },
  { name: "a label taken off", ...on("setLabels", { labels: ["bug"], applied: false }) },
  { name: "a label the project has not", ...on("setLabels", { labels: ["nope"], applied: true }) },
  { name: "a label the host will not look up", ...on("setLabels", { labels: ["bug"], applied: true }, fails("/labels/bug", "GET")) },
  { name: "the people to ask", ...on("reviewerCandidates", {}) },
  { name: "people sought by name", ...on("reviewerCandidates", { query: "auth" }) },
  { name: "a review asked for", ...on("requestReviewers", { reviewers: [{ id: "2", kind: "user" }], requested: true }) },
  { name: "a reviewer taken off", ...on("requestReviewers", { reviewers: [{ id: "1", kind: "user" }], requested: false }) },
  {
    name: "line counts",
    method: "listStats",
    input: { refs: [reference, { ...reference, number: 3 }, { ...reference, number: 99 }] },
  },
  { name: "line counts of a host that fails", method: "listStats", input: { refs: [reference] }, over: (path) => (path === "graphql" ? { fail: true } : undefined) },
];

/** The reads that change something: every other method, and `glab mr`. */
const writes = (asked) =>
  asked.filter(({ args, stdin }) =>
    args[0] !== "api" || (args[1] === "graphql" ? JSON.parse(stdin).query.startsWith("mutation") : args.includes("--method") && method(args) !== "GET"),
  );

// What the pipeline of the head says, and the logs of its jobs.
const piped = (path, verb) => (verb === "GET" && path?.startsWith(`${PATH}/merge_requests/4?`) ? request(4, { changes_count: "1", head_pipeline: pipeline }) : undefined);
const staged = (path, verb, args, stdin) => {
  if (path !== "graphql" || !JSON.parse(stdin).query.includes("stages(first: 100)")) return undefined;
  const build = (id, over = {}) => ({ id: `gid://gitlab/Ci::Build/${id}`, name: `job-${id}`, status: "FAILED", allowFailure: false, retried: false, webPath: `/acme/group/app/-/jobs/${id}`, detailedStatus: { label: "failed", detailsPath: `/acme/group/app/-/jobs/${id}` }, ...over });
  const external = { id: "gid://gitlab/GenericCommitStatus/13", name: "outside", status: "FAILED", webPath: null, detailedStatus: { label: "failed", detailsPath: "https://elsewhere.example.test/-/jobs/13" } };
  const nodes = [build(11), build(12, { status: "SUCCESS" }), external];
  return { data: { project: { mergeRequest: { headPipeline: { path: "/acme/group/app/-/pipelines/77", project: { id: "gid://gitlab/Project/7" }, stages: { pageInfo: { hasNextPage: false }, nodes: [{ name: "test", status: "failed", detailedStatus: null, jobs: { pageInfo: { hasNextPage: false }, nodes } }] } } } } } };
};
const JOBS = [
  { name: "the failed job's log", method: "checkLogs", input: {} },
  { name: "one job's log by name", method: "checkLogs", input: { check: "test / job-12" } },
  { name: "the failed jobs run again", method: "rerunChecks", input: {} },
  { name: "one job run again", method: "rerunChecks", input: { check: "test / job-12" } },
  { name: "another system's status run again", method: "rerunChecks", input: { check: "test / outside" } },
  { name: "a job the host will not run again", method: "rerunChecks", input: { check: "test / job-11" }, over: (path, verb) => (verb === "POST" && path.endsWith("/retry") ? { fail: true } : undefined) },
];
CASES.push(...JOBS.map((each) => ({ ...each, checked: true, input: { ...reference, ...each.input }, over: (path, verb, args, stdin) => each.over?.(path, verb, args, stdin) ?? piped(path, verb) ?? staged(path, verb, args, stdin) })));

const recorded = [];
for (const test of CASES) {
  const upstream = serve({ answering: standIn(test.over) });
  let checks;
  if (test.checked) {
    const detail = await upstream.call((pullRequests) => pullRequests.detail(reference));
    checks = detail.ok.checks;
    upstream.taken();
  }
  const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input));
  const asked = upstream.taken();
  await upstream.dispose();
  recorded.push({ name: test.name, method: test.method, input: test.input, ...(checks && { checks }), answer: said, asked, writes: writes(asked).map(({ args, stdin }) => ({ args, ...(stdin === undefined ? {} : { stdin }) })) });
  const failed = asked.filter((each) => each.reply.fail).map((each) => each.args.join(" "));
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : JSON.stringify(said.ok).slice(0, 80), failed.length ? `FAILED ${failed}` : "", writes(asked).length);
}

// A project whose open merge requests take more than one page of the list.
const MANY = [9, 8, 7, 6, 5].map((iid) => request(iid));
const paged = (path) => {
  if (!path?.startsWith(`${PATH}/merge_requests?`)) return undefined;
  const asked = new URLSearchParams(path.slice(path.indexOf("?") + 1));
  const size = Number(asked.get("per_page"));
  const from = (Number(asked.get("page")) - 1) * size;
  return MANY.slice(from, from + size);
};
{
  const upstream = serve({ answering: standIn(paged) });
  const pages = [];
  let input = { state: "open", limit: 2 };
  while (input) {
    const said = await upstream.call((pullRequests) => pullRequests.list(input));
    pages.push({ input, answer: said, asked: upstream.taken() });
    console.log("a page of the list", said.ok.entries.map((each) => each.number).join(), JSON.stringify(said.ok.nextCursors));
    const more = Object.keys(said.ok.nextCursors ?? {}).length > 0 && pages.length < 5;
    input = more ? { state: "open", limit: 2, cursors: said.ok.nextCursors } : null;
  }
  await upstream.dispose();
  writeExpected("gitlab_pages", pages);
}

// The files a reader ticks, which GitLab keeps no record of.
{
  const rows = new Map();
  const keyOf = (s, path) => JSON.stringify([s.provider, s.host, s.repository, s.number, s.viewer, path]);
  const ofScope = (s) => (row) => ["provider", "host", "repository", "number", "viewer"].every((name) => row[name] === s[name]);
  const viewed = {
    list: (scope) => Effect.sync(() => ({ files: [...rows.values()].filter(ofScope(scope)).sort((a, b) => (a.path < b.path ? -1 : 1)).map(({ path, revision }) => ({ path, revision })), truncated: false })),
    set: ({ files, viewedAt, ...scope }) =>
      Effect.sync(() => {
        for (const { path, revision, viewed } of files) {
          if (viewed) rows.set(keyOf(scope, path), { ...scope, path, revision });
          else rows.delete(keyOf(scope, path));
        }
      }),
  };
  const set = (...files) => ({ method: "setFilesViewed", input: { ...reference, files } });
  const read = { method: "filesViewed", input: reference };
  const STEPS = [
    read,
    set({ path: "a.ts", viewed: true }),
    set({ path: "b.ts", viewed: true, revision: "seen-earlier" }, { path: "gone.ts", viewed: true }),
    read,
    set({ path: "a.ts", viewed: false }),
    read,
  ];
  const upstream = serve({ answering: standIn(), viewed });
  const steps = [];
  for (const step of STEPS) {
    const said = await upstream.call((pullRequests) => pullRequests[step.method](step.input));
    steps.push({ ...step, answer: said, asked: upstream.taken(), rows: [...rows.values()].sort((a, b) => (a.path < b.path ? -1 : 1)) });
    console.log(step.method, JSON.stringify(said).slice(0, 200));
  }
  await upstream.dispose();
  writeExpected("gitlab_viewed", steps);
}
writeExpected("gitlab_act", recorded);
