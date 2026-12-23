// What upstream asks Cursor Origin and answers for a project there: the pages
// (`PullRequestService` over the Origin provider), and the branch's pull
// request, one by name, a checkout and a new one
// (`OriginSourceControlProvider`). The program `origin` is scripted and a
// server of this script's own is in the place of api.cursor.com. Accounts,
// tokens and answers are invented.

import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as http from "node:http";
import https from "node:https";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const REPO = "/v1/origin/repos/acme/web";
const sha = (digit) => digit.repeat(40);
const person = (name) => ({ user: { id: `id-${name}`, email: `${name}@example.test`, displayName: `${name} Person`, handle: name } });
const pull = (number, over = {}) => ({
  // 64-bit numbers arrive as text.
  number: String(number),
  state: "open",
  draft: false,
  merged: false,
  title: `Change ${number}`,
  body: `What change ${number} does.`,
  head: { ref: `feature/${number}`, sha: sha("b") },
  base: { ref: "main", sha: sha("a") },
  author: person("author-one"),
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: `2026-01-02T00:00:0${number}Z`,
  additions: "3",
  deletions: 1,
  changedFiles: "2",
  labels: [{ name: "bug", color: "#d73a4a", description: "It is broken" }, { name: "plain" }],
  webUrl: `https://cursor.com/codebase/acme/web/pull/${number}`,
  version: { number: "2", headSha: sha("b"), baseSha: sha("a"), potentialMergeCommit: { state: "prepared", baseSha: sha("a") } },
  ...over,
});
const PULLS = {
  // Stacked on one that is merged, and on one that is open.
  1: pull(1, { stack: { parentPullRequest: { number: 5 } } }),
  8: pull(8, { stack: { parentPullRequest: { number: "4" } } }),
  2: pull(2, { author: { app: { id: "id-robot", displayName: "Robot" } }, base: { ref: "release", sha: sha("e") } }),
  3: pull(3, { draft: true, author: null, updatedAt: null, labels: null, version: null, additions: null, body: null }),
  4: pull(4),
  5: pull(5, { state: "merged", merged: true, mergedAt: "2026-01-03T00:00:00Z", closedAt: "2026-01-03T00:00:00Z" }),
  6: pull(6, { state: "closed", closedAt: "2026-01-03T00:00:00Z", author: { serviceAccount: { id: "id-service" } } }),
  7: pull(7, { version: { headSha: sha("b"), baseSha: sha("a"), potentialMergeCommit: { state: "merge_conflict" } } }),
};
const at = (minute) => `2026-01-01T12:${String(minute).padStart(2, "0")}:00Z`;
const comment = (id, over = {}) => ({ id: `c-${id}`, body: `Comment ${id}.`, author: person("author-two"), createdAt: at(id), updatedAt: at(id), ...over });
const thread = (id, over = {}) => ({ id: `t/${id}`, path: "src/a.ts", side: "right", startLine: "1", endLine: "2", version: { headSha: sha("b") }, ...over });
const COMMENTS = [
  comment(1),
  comment(2, { thread: thread(1) }),
  comment(3, { thread: thread(1), author: person("octo"), updatedAt: at(30) }),
  comment(4, { thread: thread(2, { side: "left", resolvedAt: at(40), version: { headSha: sha("9") } }) }),
  comment(5, { thread: thread(3, { startLine: null, endLine: null, side: null }), body: null }),
];
const REVIEWS = [
  { id: "r-1", author: person("author-two"), verdict: "approve", body: "Fine.", submittedAt: at(6) },
  { id: "r-2", author: person("octo"), verdict: "request_changes", body: null, submittedAt: at(7) },
  { id: "r-3", author: person("octo"), verdict: "comment", body: "Hm.", submittedAt: at(8), dismissal: { dismissedAt: at(9) } },
];
const COMMITS = [
  { sha: sha("b"), commit: { author: { date: at(1) }, committer: { date: at(2) }, message: "The second change\n\nwith a body" }, stats: { additions: "3", deletions: "1" } },
  { sha: sha("9"), commit: { message: "The first change" } },
];
const FILES = [
  { filename: "src/a.ts", status: "modified", patch: "@@ -1 +1 @@\n-one\n+two", changes: 2 },
  { filename: "src/new name.ts", previousFilename: "src/old.ts", status: "renamed", patch: "@@ -1 +1 @@\n-a\n+b\n", changes: "2" },
  { filename: "src/added.ts", status: "added", patch: "@@ -0,0 +1 @@\n+x" },
  { filename: "src/gone.ts", status: "removed", patch: "@@ -1 +0,0 @@\n-x" },
];
const RUNS = [
  { name: "build", status: "completed", conclusion: "success", detailsUrl: "https://ci.example.test/1", output: { title: "Built" } },
  { name: "lint", status: "in_progress", detailsUrl: null },
  { name: "deploy", status: "completed", conclusion: "skipped" },
];
const LONG = "a-token-that-is-longer-than-the-cursor-of-a-list-may-carry-".repeat(4);

/** What Origin holds, by path and query. */
const answer = (url, method) => {
  const path = url.pathname;
  const query = url.searchParams;
  if (method !== "GET") return { status: method === "POST" ? 201 : 200, body: { id: "made" } };
  if (path === REPO) return { body: { name: "web", fullName: "acme/web", owner: { slug: "acme" }, defaultBranch: "main", allowMergeCommit: false, allowSquashMerge: true } };
  if (path === `${REPO}/pulls`) {
    const head = query.get("head");
    const state = query.get("state");
    const listed = [PULLS[4], PULLS[3], PULLS[2], PULLS[7], PULLS[6], PULLS[5]]
      .filter((each) => state === "all" || each.state === state)
      .filter((each) => head === null || each.head.ref === head)
      .filter((each) => query.get("author") === null || each.author?.user);
    if (head === null && state === "open") {
      return query.get("pageToken") === LONG ? { body: { pullRequests: listed.slice(2), nextPageToken: "" } } : { body: { pullRequests: listed.slice(0, 2), nextPageToken: LONG } };
    }
    return { body: { pullRequests: listed } };
  }
  if (path === `${REPO}/git/ref/heads%2Fmain`) return { body: { object: { sha: sha("a") } } };
  if (path === `${REPO}/git/ref/heads%2Frelease`) return { body: { object: { sha: sha("f") } } };
  const one = new RegExp(`^${REPO}/pulls/(\\d+)(/[a-z]+)?$`).exec(path);
  const found = one && PULLS[one[1]];
  if (found) {
    switch (one[2]) {
      case undefined:
        return { body: found };
      case "/comments":
        return query.get("pageToken") === "more" ? { body: { comments: COMMENTS.slice(3) } } : { body: { comments: COMMENTS.slice(0, 3), nextPageToken: "more" } };
      case "/reviews":
        return { body: { reviews: REVIEWS } };
      case "/commits":
        return { body: { commits: COMMITS } };
      case "/files":
        return { body: { files: FILES } };
      case "/mergeability":
        return { body: { verdict: "mergeable", headSha: sha("b"), blockers: [] } };
    }
  }
  if (path === `${REPO}/commits/${sha("b")}/check-runs`) return { body: { checkRuns: RUNS } };
  if (path === `${REPO}/commits/${sha("9")}/files`) return { body: { files: FILES.slice(0, 1) } };
  return { status: 404, body: { message: "Not recorded" } };
};

let change;
let asked = [];
const server = http.createServer((request, response) => {
  let text = "";
  request.on("data", (chunk) => (text += chunk));
  request.on("end", () => {
    const url = new URL(request.url, "https://api.cursor.com");
    const reply = change?.(url, request.method) ?? answer(url, request.method);
    if (reply.status === 0) return request.socket.destroy();
    const body = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body ?? {});
    asked.push({
      method: request.method,
      path: request.url,
      authorization: request.headers.authorization ?? null,
      ...(text ? { contentType: request.headers["content-type"], sent: text } : {}),
      reply: { status: reply.status ?? 200, ...(reply.headers ? { headers: reply.headers } : {}), body },
    });
    response.writeHead(reply.status ?? 200, { "content-type": "application/json", ...reply.headers });
    response.end(body);
  });
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
// Upstream's address is fixed, so what it sends there is sent here.
https.request = (url, options) => {
  if (url.origin !== "https://api.cursor.com") throw new Error(`asked ${url.origin}`);
  return http.request(new URL(url.pathname + url.search, `http://127.0.0.1:${server.address().port}`), { ...options, agent: undefined });
};
syncBuiltinESMExports();

const { Effect, Layer, ManagedRuntime, Option, RateLimit } = await import("./harness.mjs");
const { file, pkg, writeExpected } = await import("./lib.mjs");
const PubSub = await pkg("effect/PubSub");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process/ChildProcessSpawner");

const apps = "apps/server/src";
const Service = await file(`${apps}/pullRequest/PullRequestService.ts`);
const Registry = await file(`${apps}/pullRequest/PullRequestProviderRegistry.ts`);
const ReadCache = await file(`${apps}/pullRequest/PullRequestReadCache.ts`);
const Viewed = await file(`${apps}/persistence/PullRequestFilesViewed.ts`);
const Settings = await file(`${apps}/serverSettings.ts`);
const Projects = await file(`${apps}/project/ProjectService.ts`);
const Identities = await file(`${apps}/project/RepositoryIdentityResolver.ts`);
const SourceControl = await file(`${apps}/sourceControl/SourceControlProviderRegistry.ts`);
const Contracts = await file("packages/contracts/src/settings.ts");
const origin = "packages/source-control-cursor-origin/src/server";
const Provider = await file(`${origin}/OriginPullRequestProvider.ts`);
const Cli = await file(`${origin}/OriginCli.ts`);
const Forge = await file(`${origin}/OriginSourceControlProvider.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");

const REMOTE = "https://origin.cursor.com/acme/web.git";
const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: "origin.cursor.com/acme/web",
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: REMOTE },
    provider: "cursor-origin",
    owner: "acme",
    name: "web",
    displayName: "acme/web",
  },
  scripts: [],
};

const picture = (name) => ({ id: `id-${name}`, avatarUrl: `https://example.test/${name}.png` });
const SIGNED_IN = {
  "auth token": { stdout: "test-token\n" },
  "auth status --json": { stdout: JSON.stringify({ authenticated: true, tokenValid: true, account: { email: "octo@example.test" } }) },
};
/** The token is there, and whose it is cannot be read. */
const NAMELESS = { ...SIGNED_IN, "auth status --json": { stderr: "Error: the keychain is locked\n", exitCode: 1 } };
const SIGNED_OUT = { "auth token": { stderr: "Error: not authenticated\n", exitCode: 1 }, "auth status --json": { stdout: JSON.stringify({ authenticated: false }) } };
/** What `origin` prints for `args`. */
const printed = (args, programs) => {
  const line = args.join(" ");
  const scripted = programs[line];
  if (scripted) return scripted;
  if (line.startsWith("pr list ")) return { stdout: JSON.stringify([{ author: picture("author-one") }, { author: picture("robot") }]) };
  if (line.startsWith("pr view ")) return { stdout: JSON.stringify({ author: picture("author-one"), comments: [{ author: picture("author-two") }] }) };
  if (line.startsWith("pr checkout ")) return { stdout: "" };
  throw new Error(line);
};

const bin = mkdtempSync(join(tmpdir(), "origin-"));
writeFileSync(join(bin, "origin"), "", { mode: 0o755 });
const layers = ({ programs = SIGNED_IN, git = {} } = {}) => {
  let ran = [];
  const run = (input) => {
    ran.push(input.args);
    const { stdout = "", stderr = "", exitCode = 0 } = printed(input.args, programs);
    return Effect.succeed({ exitCode: Spawner.ExitCode(exitCode), stdout, stderr, stdoutTruncated: false, stderrTruncated: false });
  };
  const layer = Cli.layer.pipe(
    Layer.provideMerge(TestHost.layer({ process: { run }, git })),
    Layer.provideMerge(NodeServices.layer),
    Layer.provideMerge(Layer.succeed(HostProcess.Environment, { PATH: bin })),
  );
  return { layer, ran: () => ran.splice(0) };
};
const taken = () => asked.splice(0);

const outcome = (effect) =>
  effect.pipe(
    Effect.match({
      onSuccess: (ok) => ({ ok: ok === undefined ? null : JSON.parse(JSON.stringify(ok)) }),
      onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
    }),
  );

const pages = (options = {}) => {
  const { layer, ran } = layers(options);
  change = options.change;
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const provider = yield* Provider.make;
      return Service.layer.pipe(Layer.provide(Layer.succeed(Registry.PullRequestProviderRegistry, Registry.fromProviders([provider]))));
    }),
  );
  const runtime = ManagedRuntime.make(
    service.pipe(
      Layer.provide(layer),
      Layer.provide(NodeCrypto.layerDigest),
      Layer.provide(RateLimit.layer),
      Layer.provide(
        Layer.mock(Settings.ServerSettingsService)({
          getSettings: Effect.succeed(Contracts.DEFAULT_SERVER_SETTINGS),
          subscribeChanges: PubSub.unbounded().pipe(Effect.flatMap(PubSub.subscribe)),
        }),
      ),
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: () => Effect.succeed([project]),
          getShell: () => Effect.succeed(Option.some(project)),
          topologyRevision: Effect.succeed(0),
        }),
      ),
      Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
      Layer.provide(
        Layer.mock(SourceControl.SourceControlProviderRegistry)({
          get: () => Effect.succeed({}),
          resolveHandle: () => Effect.die("no remote is unrecognized"),
        }),
      ),
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)({ list: () => Effect.succeed([]) })),
      Layer.provide(Layer.succeed(ReadCache.PullRequestReadCache, { get: (_key, lookup) => lookup, invalidate: () => Effect.void })),
      Layer.provide(NodeCrypto.layerSecureRandom),
    ),
  );
  return {
    ran,
    // `waited` for what a person waits for, which the pause does not hold back.
    call: (method, input, callOptions, waited = false) =>
      runtime.runPromise(
        Effect.gen(function* () {
          const pullRequests = yield* Service.PullRequestService;
          return yield* outcome(pullRequests[method](input, callOptions)).pipe(Effect.provideService(RateLimit.Interactive, waited));
        }),
      ),
    dispose: () => runtime.dispose(),
  };
};
const said = (answered) => {
  if (answered.error) delete answered.error.cause;
  return answered;
};
const told = (name, answered) => console.log(name, answered.error ? JSON.stringify(answered.error).slice(0, 220) : "ok");

const reference = { provider: "cursor-origin", host: "origin.cursor.com", projectId: "app", repository: "acme/web", number: 4 };
const of = (number) => ({ ...reference, number });
const read = (name, method, input, more = {}) => ({ name, method, input, ...more });
const CASES = [
  // Before the detail, which upstream would answer the checks from.
  read("its checks", "checks", reference),
  read("its lines by kind", "changeBreakdown", reference),
  read("the open ones", "list", { state: "open" }),
  read("the next open ones", "list", { state: "open" }, { next: true }),
  read("the merged ones", "list", { state: "merged" }),
  read("the closed ones", "list", { state: "closed" }),
  read("all of them", "list", { state: "all" }),
  read("the reader's own", "list", { state: "all", involvement: "authored" }),
  read("a place in the list that is forgotten", "list", { state: "open", cursors: { "app acme/web": "2026-01-02T00:00:04Z|1|4|zzzz-9" } }),
  read("one pull request", "detail", reference),
  read("a merged one", "detail", of(5)),
  read("a draft of nobody", "detail", of(3)),
  read("one whose base has moved", "detail", of(2)),
  read("one with conflicts", "detail", of(7)),
  read("a closed one", "detail", of(6)),
  read("a missing one", "detail", of(9)),
  read("its activity", "activity", reference),
  read("a preview", "preview", reference),
  read("a preview of a missing one", "preview", of(9)),
  read("a summary", "summary", reference),
  read("a summary of a merged one", "summary", of(5)),
  read("the change", "diff", reference),
  read("one commit of it", "diff", { ...reference, commit: sha("9") }),
  read("a commit it does not have", "diff", { ...reference, commit: sha("7") }),
  read("the sides of a file", "diffFileContents", { ...reference, changeType: "modified", oldPath: "src/a.ts", newPath: "src/a.ts" }),
  read("the files seen", "filesViewed", reference),
];

const on = (suffix, status, body = { message: "No" }, headers) => (url, method) =>
  method === "GET" && url.pathname.endsWith(suffix) ? { status, body, ...(headers ? { headers } : {}) } : undefined;
const all = (status, body = { message: "No" }, headers) => () => ({ status, body, ...(headers ? { headers } : {}) });
const list = (name, change, more) => read(name, "list", { state: "open" }, { change, ...more });
const FAILING = [
  list("a refused token, the list", all(401)),
  list("the list fails", all(500)),
  list("the list is forbidden", all(403, { error: { message: "Ask your admin" } })),
  list("the list cannot be read", all(200, "<html>")),
  list("the list says nothing", all(200, "")),
  list("signed out", undefined, { programs: SIGNED_OUT }),
  read("signed out, the detail", "detail", reference, { programs: SIGNED_OUT }),
  read("a refused token, the detail", "detail", reference, { change: all(401) }),
  read("the detail is limited", "detail", reference, { change: all(429, {}, { "retry-after": "60" }) }),
  read("the detail fails", "detail", reference, { change: on("/pulls/4", 502, "bad gateway") }),
  read("the detail without its checks", "detail", reference, { change: on("/check-runs", 500) }),
  read("the detail without the repository", "detail", reference, { change: on("/acme/web", 500) }),
  read("the detail without the base", "detail", reference, { change: on("heads%2Fmain", 500) }),
  read("the detail while the checks are limited", "detail", reference, { change: on("/check-runs", 429) }),
  read("the detail of nobody known", "detail", reference, { programs: NAMELESS, nameless: true }),
  read("the detail without a head", "detail", reference, { change: on("/pulls/4", 200, pull(4, { head: { ref: "feature/4" }, version: null })) }),
  read("the checks fail", "checks", reference, { change: on("/check-runs", 500) }),
  read("the activity without its reviews", "activity", reference, { change: on("/reviews", 500) }),
  read("the activity of a missing one", "activity", of(9)),
  read("the change fails", "diff", reference, { change: on("/files", 500) }),
  read("a large change", "diff", reference, { change: on("/files", 200, { files: [...FILES, { filename: "big.bin", status: "modified", changes: 9 }] }) }),
  read("the summary fails", "summary", reference, { change: on("/pulls/4", 500) }),
];

const writing = (name, method, more, options = {}) => ({ name, method, input: { ...reference, ...more }, ...options });
const failingWrite = (status, body = { message: "No" }, headers) => (_url, method) =>
  method === "GET" ? undefined : { status, body, ...(headers ? { headers } : {}) };
const acting = (name, more, options) => writing(name, "runAction", more, options);
const review = (name, verdict, body, more = {}, options) => writing(name, "submitReview", { verdict, body, comments: [], ...more }, options);
const WRITES = [
  writing("a comment", "comment", { body: 'Say "more" — à é\n\n`code`' }),
  writing("a blank comment", "comment", { body: "  " }),
  writing("an answer", "replyToThread", { threadId: "t/1", body: "Yes." }),
  writing("resolving", "setThreadResolution", { threadId: "t/1", resolved: true }),
  writing("opening again", "setThreadResolution", { threadId: "t/1", resolved: false }),
  writing("a comment that is refused", "comment", { body: "x" }, { change: failingWrite(403, { message: "Read only" }) }),
  writing("a comment on a missing one", "comment", { body: "x" }, { change: failingWrite(404) }),
  writing("a comment that is limited", "comment", { body: "x" }, { change: failingWrite(429, {}) }),
  writing("a comment with a refused token", "comment", { body: "x" }, { change: failingWrite(401) }),
  writing("a comment that is not read", "comment", { body: "x" }, { change: failingWrite(200, "<html>") }),
  writing("a comment that fails", "comment", { body: "x" }, { change: failingWrite(500) }),
  acting("merging", { action: "merge" }),
  acting("merging by squash", { action: "merge", mergeMethod: "squash" }),
  acting("merging by a merge commit", { action: "merge", mergeMethod: "merge" }),
  acting("merging by a rebase", { action: "merge", mergeMethod: "rebase" }),
  acting("merging the head that was read", { action: "merge", expectedHeadSha: sha("b") }),
  acting("merging a head that is named short", { action: "merge", expectedHeadSha: "bbbbbbb" }),
  acting("merging a head that has moved", { action: "merge", expectedHeadSha: sha("c") }),
  acting("merging a head that nobody names", { action: "merge", expectedHeadSha: sha("b") }, { change: on("/pulls/4", 200, pull(4, { head: { ref: "feature/4" } })) }),
  acting("merging one on top of an open one", { number: 8, action: "merge" }),
  acting("merging one on top of a merged one", { number: 1, action: "merge" }),
  acting("merging one whose parent cannot be read", { number: 8, action: "merge" }, { change: on("/pulls/4", 500) }),
  acting("merging one that cannot be read", { action: "merge" }, { change: on("/pulls/4", 500) }),
  acting("merging is refused", { action: "merge" }, { change: failingWrite(400, { error: { message: "Checks are missing" } }) }),
  acting("merging while somebody pushes", { action: "merge" }, { change: failingWrite(409, { message: "Head moved" }) }),
  acting("merging and no clear answer", { action: "merge" }, { change: failingWrite(502, "bad gateway") }),
  acting("closing", { action: "close" }),
  acting("closing a head that has moved", { action: "close", expectedHeadSha: sha("c") }),
  acting("opening it again", { number: 6, action: "reopen" }),
  acting("opening a draft again", { number: 6, action: "reopen" }, { change: on("/pulls/6", 200, pull(6, { state: "closed", draft: true })) }),
  acting("opening one that is open", { action: "reopen" }),
  acting("opening one that is merged", { number: 5, action: "reopen" }),
  acting("ready", { number: 3, action: "ready" }),
  acting("a closed one is ready", { number: 6, action: "ready" }),
  acting("a draft", { action: "draft" }),
  acting("updating the branch", { action: "update-branch" }),
  acting("merging later", { action: "enable-auto-merge" }),
  acting("deleting the branch", { action: "delete-branch" }),
  acting("closing by an update", { action: "close", updateMethod: "merge" }),
  acting("merging a stack", { action: "merge", stackNumber: 1 }),
  review("approving", "approve", ""),
  review("approving with a word", "approve", "Fine."),
  review("asking for changes", "request-changes", "Not yet."),
  review("asking for changes without a word", "request-changes", " "),
  review("an empty review", "comment", ""),
  review("a review of lines", "comment", "", {
    comments: [
      { path: "src/a.ts", position: { kind: "added", newLine: 3 }, body: "Here." },
      { path: "src/a.ts", position: { kind: "deleted", oldLine: 4 }, body: "There." },
      { path: "src/new name.ts", oldPath: "src/old.ts", position: { kind: "context", oldLine: 5, newLine: 6, side: "left" }, body: "Before." },
      { path: "src/a.ts", position: { kind: "context", oldLine: 5, newLine: 6, side: "right" }, body: "After." },
    ],
  }),
  review("a review of several lines", "comment", "", {
    comments: [
      { path: "src/a.ts", startPosition: { kind: "context", oldLine: 1, newLine: 2, side: "right" }, position: { kind: "added", newLine: 5 }, body: "These." },
    ],
  }),
  review("a review of lines on both sides", "comment", "", {
    comments: [{ path: "src/a.ts", startPosition: { kind: "deleted", oldLine: 2 }, position: { kind: "added", newLine: 5 }, body: "These." }],
  }),
  review("a review while somebody pushes", "approve", "", { expectedHeadSha: sha("b") }, { change: on("/pulls/4", 200, pull(4, { version: { number: "1", headSha: sha("9") } })) }),
  review("a review of the head that was read", "approve", "", { expectedHeadSha: sha("b") }),
  review("a review of a head that has moved", "approve", "", { expectedHeadSha: sha("c") }),
  review("a review and no clear answer", "approve", "", {}, { change: failingWrite(500) }),
  writing("a title", "update", { title: 'Say "more"' }),
  writing("a description", "update", { body: "" }),
  writing("both", "update", { title: "A", body: "B" }),
  writing("nothing", "update", {}),
  writing("edits by maintainers", "update", { title: "A", maintainerCanModify: true }),
  writing("a comment again", "updateComment", { commentId: "c/1", kind: "issue-comment", body: "Better." }),
  writing("a comment on a line again", "updateComment", { commentId: "c-2", kind: "review-comment", body: "Better." }),
  writing("a comment again, blank", "updateComment", { commentId: "c-1", kind: "issue-comment", body: " " }),
  writing("a reaction", "setReaction", { subjectId: "c-1", content: "heart", reacted: true }),
  writing("labels", "setLabels", { add: ["bug"], remove: [] }),
  writing("asking for a review", "requestReviewers", { reviewers: ["octo"], requested: true }),
  writing("who may review", "reviewerCandidates", {}),
  writing("which labels", "labelCandidates", {}),
];

const step = (method, input, more = {}) => ({ method, input, ...more });
const LIMITED = [
  {
    name: "a limit pauses the pages and not who waits",
    change: on("/pulls/4", 429, {}, { "retry-after": "60" }),
    steps: [step("summary", reference), step("summary", of(5)), step("summary", of(5), { waited: true }), step("comment", { ...reference, body: "x" })],
  },
];

const recorded = [];
const shared = pages();
let cursors;
for (const { next, ...test } of CASES) {
  if (next) test.input = { ...test.input, cursors };
  const answered = said(await shared.call(test.method, test.input));
  if (test.name === "the open ones") cursors = answered.ok.nextCursors;
  recorded.push({ ...test, answer: answered, asked: taken(), programs: shared.ran() });
  told(test.name, answered);
}
await shared.dispose();
for (const { change: over, programs, ...test } of FAILING) {
  const failing = pages({ change: over, programs });
  const answered = said(await failing.call(test.method, test.input));
  await failing.dispose();
  recorded.push({ ...test, ...(programs === SIGNED_OUT ? { signedOut: true } : {}), answer: answered, asked: taken(), programs: failing.ran() });
  told(test.name, answered);
}
/** The pull request a write is about, which talia reads where upstream does not. */
const served = (number, over) => {
  const url = new URL(`${REPO}/pulls/${number}`, "https://api.cursor.com");
  const { status = 200, body } = over?.(url, "GET") ?? answer(url, "GET");
  return { method: "GET", path: url.pathname, reply: { status, body: JSON.stringify(body) } };
};
const writes = [];
for (const { change: over, ...test } of WRITES) {
  const writer = pages({ change: over });
  const answered = said(await writer.call(test.method, test.input));
  await writer.dispose();
  const pinned = ["runAction", "submitReview"].includes(test.method);
  writes.push({ ...test, answer: answered, asked: taken(), ...(pinned ? { pull: served(test.input.number, over) } : {}) });
  told(test.name, answered);
}
const limited = [];
for (const { name, change: over, steps } of LIMITED) {
  const paused = pages({ change: over });
  const done = [];
  for (const one of steps) {
    const answered = said(await paused.call(one.method, one.input, undefined, one.waited));
    done.push({ ...one, answer: answered, asked: taken() });
    told(`${name}: ${one.method}`, answered);
  }
  await paused.dispose();
  limited.push({ name, steps: done });
}

// The branch's pull request, one by name, a checkout and a new one.
const temporary = mkdtempSync(join(tmpdir(), "origin-body-"));
const bodyFile = join(temporary, "body.md");
const BODY = "Why it is changed.\n\n- one \"thing\"\n";
writeFileSync(bodyFile, BODY);
const open = { headSelector: "feature/4", baseRefName: "main", title: 'Say "more"', bodyFile };
const branch = (name, method, input, more = {}) => ({ name, method, input, ...more });
const checkout = (name, reference, more) => branch(name, "checkoutChangeRequest", { reference }, more);
const get = (name, reference, more) => branch(name, "getChangeRequest", { reference }, more);
const BRANCHES = [
  branch("the open one of a branch", "listChangeRequests", { headSelector: "feature/4", state: "open", limit: 100 }),
  branch("any of a branch", "listChangeRequests", { headSelector: "acme:feature/5", state: "all", limit: 100 }),
  branch("none of a branch", "listChangeRequests", { headSelector: "feature/none", state: "open", limit: 100 }),
  branch("the ones of a branch cannot be listed", "listChangeRequests", { headSelector: "feature/4", state: "open", limit: 100 }, { change: all(500) }),
  get("a number", "#4"),
  get("an address", "https://cursor.com/codebase/Acme/web/pull/5/files"),
  get("a missing number", "9"),
  get("no number", "feature/4"),
  get("another host's address", "https://git.example.test/acme/web/pull/4"),
  get("signed out", "4", { programs: SIGNED_OUT }),
  checkout("check out a number", "4"),
  checkout("check out an address", "https://www.cursor.com/codebase/acme/web/pull/4"),
  checkout("check out another repository's", "https://cursor.com/codebase/other/web/pull/4"),
  checkout("check out an option", "--force"),
  checkout("a checkout that fails", "3", { programs: { ...SIGNED_IN, "pr checkout -R acme/web --remote origin 3": { stderr: "Error: local changes\nmore\n", exitCode: 1 } } }),
  branch("opening one", "createChangeRequest", open),
  branch("opening a draft", "createChangeRequest", { ...open, headSelector: "acme:feature/4", draft: true }),
  branch("opening one that is refused", "createChangeRequest", open, { change: failingWrite(422, { message: "No commits between them" }) }),
  branch("opening one and no clear answer", "createChangeRequest", open, { change: failingWrite(500) }),
  branch("the default branch", "getDefaultBranch", {}),
  branch("the default branch cannot be read", "getDefaultBranch", {}, { change: all(404) }),
];
const remotes = { remotes: [{ name: "origin", url: REMOTE, pushUrl: Option.none(), isPrimary: true }] };
const git = {
  readConfigValue: () => Effect.succeed(REMOTE),
  resolvePrimaryRemoteName: () => Effect.succeed("origin"),
  remotes: () => Effect.succeed(Effect.succeed(remotes)),
};
const branches = [];
for (const { change: over, programs, ...test } of BRANCHES) {
  const { layer, ran } = layers({ programs, git });
  change = over;
  const runtime = ManagedRuntime.make(layer);
  const answered = await runtime.runPromise(
    Effect.gen(function* () {
      const provider = yield* Forge.make;
      return yield* outcome(provider[test.method]({ cwd: "/work/app", ...test.input }));
    }),
  );
  await runtime.dispose();
  const { bodyFile: _file, ...input } = test.input;
  const error = answered.error;
  branches.push({
    ...test,
    input,
    ...(programs ? { programs: programs === SIGNED_OUT ? "signed out" : "failing" } : {}),
    answer: error
      ? { error: { provider: error.provider, operation: error.operation, reference: error.reference ?? null, reason: error.reason ?? null, detail: error.detail, cause: error.cause?._tag ?? null } }
      : answered,
    asked: taken(),
    ran: ran(),
  });
  console.log(test.name, error ? error.detail : "ok");
}
rmSync(temporary, { recursive: true });
rmSync(bin, { recursive: true });
server.close();
writeExpected("origin", { body: BODY, pages: recorded, writes, limited, branches });
process.exit(0);
