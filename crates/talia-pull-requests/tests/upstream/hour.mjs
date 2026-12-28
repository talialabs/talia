// What an app in use costs at GitHub in an hour: upstream's own services on a
// scripted GitHub and a clock that is moved by hand, asked at the times of
// `docs/design/as-built/refreshing.md`. Prints the table that stands there; it
// records nothing. Everything is invented.
//
//   . scripts/upstream-env.sh && node crates/talia-pull-requests/tests/upstream/hour.mjs

import { Effect, Layer, layers, ManagedRuntime, Option } from "./harness.mjs";
import { now } from "./harness.mjs";
import { pull, repository, run } from "./fixtures.mjs";
import { file, pkg } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";
import { issue, row as issueRow, searched } from "../../../talia-issues/tests/upstream/fixtures.mjs";

const TestClock = await pkg("effect/testing/TestClock");
const server = "apps/server/src";
const Issues = await file(`${server}/issue/IssueService.ts`);
const Trackers = await file(`${server}/issue/IssueTrackerRegistry.ts`);
const Bindings = await file(`${server}/persistence/IssueTrackerBindings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const Tracker = await file("packages/source-control-github/src/server/GitHubIssueTracker.ts");

const HOUR = 3600;
const projects = [project("app", "Acme/App")];

/**
 * GitHub's published price of a query: the requests for each connection, by how
 * often it is reached, over a hundred, and one point at the least.
 */
const points = ({ query, variables = {} }) => {
  const tokens = query.replace(/#[^\n]*/g, "").replace(/"(?:[^"\\]|\\.)*"/g, '""').match(/\.\.\.|\$?\w+|[{}()[\]:@!=]|""/g);
  const fragments = new Map();
  let at = 0;
  const block = () => {
    const fields = [];
    at += 1;
    while (tokens[at] !== "}") {
      const field = { times: null, spread: null, inside: [] };
      if (tokens[at] === "...") {
        at += 1;
        if (tokens[at] === "on") at += 1;
        else if (/^\w/.test(tokens[at])) field.spread = tokens[at];
        if (tokens[at] !== "{" && tokens[at] !== "@") at += 1;
      } else {
        at += 1;
        if (tokens[at] === ":") at += 2;
      }
      while (tokens[at] === "(" || tokens[at] === "@") {
        if (tokens[at] === "@") {
          at += 2;
          continue;
        }
        for (let deep = 0; ; at += 1) {
          if (tokens[at] === "(") deep += 1;
          if (tokens[at] === ")" && (deep -= 1) === 0) break;
          if ((tokens[at] === "first" || tokens[at] === "last") && tokens[at + 1] === ":") {
            const said = tokens[at + 2];
            field.times = Number(said.startsWith("$") ? (variables[said.slice(1)] ?? 100) : said);
          }
        }
        at += 1;
      }
      if (tokens[at] === "{") field.inside = block();
      fields.push(field);
    }
    at += 1;
    return fields;
  };
  let whole = [];
  while (at < tokens.length) {
    const name = tokens[at] === "fragment" ? tokens[at + 1] : null;
    for (let deep = 0; tokens[at] !== "{" || deep > 0; at += 1) {
      if (tokens[at] === "(") deep += 1;
      if (tokens[at] === ")") deep -= 1;
    }
    const fields = block();
    if (name === null) whole = fields;
    else fragments.set(name, fields);
  }
  const reached = (fields, often) =>
    fields.reduce((sum, { times, spread, inside }) => {
      if (spread !== null) return sum + reached(fragments.get(spread) ?? [], often);
      return sum + (times === null ? 0 : often) + reached(inside, often * (times ?? 1));
    }, 0);
  return Math.max(1, Math.round(reached(whole, 1) / 100));
};

const listed = (number) => ({
  ...pull({ number, url: `https://github.com/Acme/App/pull/${number}` }),
  __typename: "PullRequest",
  id: `id-${number}`,
  latestReviews: { nodes: [] },
  repository: { nameWithOwner: "Acme/App" },
  stackEntry: null,
});
const page = (nodes) => ({ pageInfo: { hasNextPage: false, endCursor: null }, nodes });

const github = (running) => {
  const checks = [run("build", "COMPLETED", "SUCCESS"), ...(running ? [run("tests", "IN_PROGRESS", null)] : [])];
  const rollup = { state: running ? "PENDING" : "SUCCESS", contexts: page(checks) };
  const commits = { nodes: [{ commit: { statusCheckRollup: rollup } }] };
  const one = (number) => ({ ...listed(number), commits });
  const unknown = new Set();
  const answer = (request, headers) => {
    const { path, body } = request;
    if (path !== "/graphql" && path !== "/api/graphql") {
      // What was read before and is the same costs nothing.
      if (headers["if-none-match"] !== undefined) return { status: 304, body: null };
      const reply = (() => {
        if (path === "/user") return { id: 1, login: "octo" };
        if (path.includes("/actions/runs")) return { total_count: 0, workflow_runs: [] };
        if (path.includes("/check-runs")) return { total_count: 0, check_runs: [] };
        if (/\/status(\?|$)/.test(path)) return { state: "success", total_count: 0, statuses: [], sha: "1" };
        if (path.includes("/stacks")) return [];
        unknown.add(path);
        return {};
      })();
      return { body: reply, headers: { etag: `"${path.length}"` } };
    }
    const name = named(body);
    const number = body.variables?.number ?? 7;
    const aliased = () =>
      Object.fromEntries(
        Object.keys(body.variables)
          .filter((key) => /^_\d+_number$/.test(key))
          .map((key) => [key.replace("number", "repository"), { pullRequest: one(body.variables[key]) }]),
      );
    if (name === "PullRequestCore") return graphql({ repository: repository(one(number)) });
    if (name === "PullRequestHeads") return graphql({ repository: { pullRequests: page([]) } });
    if (name === "PullRequestSearchWithStacks") return graphql({ search: page([one(7), one(8)]) });
    if (name?.startsWith("IssueSearch")) return graphql(searched([issueRow(5, { status: null })]));
    if (name === "IssueViewer") return graphql({ viewer: { login: "octo" } });
    if (name?.startsWith("IssueDetail")) {
      const read = issue(5, { status: null, viewerCanSetStatus: true });
      const statuses = { planningStatuses: { nodes: [] } };
      return graphql({ viewer: { login: "octo" }, repository: { viewerPermission: "WRITE", ...statuses, issue: read } });
    }
    if (Object.keys(aliased()).length > 0) return graphql(aliased());
    if (name?.includes("Checks")) return graphql({ repository: { pullRequest: one(number) } });
    unknown.add(name ?? body.query.slice(0, 80));
    return { status: 500, body: { message: `unscripted ${name}` } };
  };
  return { answer, unknown };
};

/** Upstream's issue service over the same GitHub. */
const issuesOver = (answer) => {
  const { layer } = layers(answer);
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const tracker = yield* Tracker.make;
      return Issues.layer.pipe(
        Layer.provide(Layer.succeed(Trackers.IssueTrackerRegistry, Trackers.fromTrackers([tracker]))),
      );
    }),
  );
  return ManagedRuntime.make(
    service.pipe(
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: () => Effect.succeed(projects),
          getShell: () => Effect.succeed(Option.some(projects[0])),
        }),
      ),
      Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
      Layer.provide(
        Layer.mock(Bindings.IssueTrackerBindingsRepository)({ list: () => Effect.succeed(new Map()) }),
      ),
      Layer.provideMerge(layer),
      Layer.provideMerge(TestClock.layer()),
    ),
  );
};

const every = (seconds, from = 0) =>
  Array.from({ length: Math.ceil((HOUR - from) / seconds) }, (_, at) => from + at * seconds);
const linked = { projectId: "app", repository: "Acme/App", number: 7 };
const theIssue = { projectId: "app", tracker: "github", host: "github.com", scope: "Acme/App", key: "5" };
const pulls = (method, input, times) => ({ of: "pulls", method, input, times });
const issues = (method, input, times) => ({ of: "issues", method, input, times });

// The server's own sync of a linked pull request that somebody works on.
const sync = { ...pulls("summary", linked, every(60)), options: { recoverTransientFailure: false } };
// A row of a thread whose pull request is known by its branch.
const byBranch = pulls("summary", { ...linked, number: 9 }, every(60));
const lists = (times) =>
  ["all", "authored", "reviewing"].map((involvement) =>
    pulls("list", { state: "open", involvement, limit: 99 }, times),
  );
const issueList = (times) => issues("list", { state: "open", involvement: "all", limit: 50 }, times);
const card = (running) => [
  pulls("detail", { ...linked, allowStale: false }, every(600)),
  pulls("checks", linked, every(running ? 45 : 60, running ? 45 : 60)),
];
const readOnce = [pulls("detail", { ...linked, allowStale: false }, [0]), issues("detail", theIssue, [0])];
const together = (holds) => ({ of: "together", holds, times: every(60) });

/** By place: what one app asks, in T3 Code, in the native app before and after. The server's own is apart. */
const thread = (running) => ({
  running,
  own: [sync],
  t3: [...card(running), issues("detail", theIssue, [0]), byBranch],
  before: [...readOnce, byBranch],
  after: [...card(running), together(true), byBranch],
});
const PLACES = {
  "thread open, checks at rest": thread(false),
  "thread open, checks running all hour": thread(true),
  "list of pull requests open": { own: [], t3: lists(every(300)), before: lists([0]), after: lists(every(300)) },
  "list of issues open": { own: [], t3: [issueList(every(300))], before: [issueList([0])], after: [issueList(every(300))] },
  "app in the background": { own: [sync], t3: [], before: [byBranch], after: [byBranch] },
};

// `issues.summaries` for GitHub is talia's own (`talia-issues/src/github/summaries.rs`): one request
// of one point, held for 30 s. `two_apps_that_look_every_minute_cost_what_one_does` holds it to that.
const SUMMARIES = { price: 1, holds: 30 };

const count = async ({ own, running = false }, asks, apps, apart) => {
  const { answer, unknown } = github(running);
  const seen = { graphql: 0, points: 0, rest: 0, free: 0 };
  const byName = {};
  const noted = (request, headers) => {
    const reply = answer(request, headers);
    const name = request.path.endsWith("/graphql") ? (named(request.body) ?? "?") : `REST ${request.path.replace(/\?.*/, "")}`;
    byName[name] = (byName[name] ?? 0) + 1;
    if (request.path.endsWith("/graphql")) {
      seen.graphql += 1;
      seen.points += points(request.body);
    } else if (reply.status === 304) seen.free += 1;
    else seen.rest += 1;
    return reply;
  };
  const service = serve(noted, projects, { under: TestClock.layer() });
  const tracker = issuesOver(noted);
  const calls = own.flatMap((ask) => ask.times.map((time) => ({ time, ask })));
  for (let app = 0; app < apps; app += 1) {
    calls.push(...asks.flatMap((ask) => ask.times.map((time) => ({ time: time + app * apart, ask }))));
  }
  calls.sort((a, b) => a.time - b.time);
  let read = Number.NEGATIVE_INFINITY;
  const failed = new Set();
  for (const time of new Set(calls.map((call) => call.time))) {
    await service.runtime.runPromise(TestClock.setTime(now + time * 1000));
    await tracker.runPromise(TestClock.setTime(now + time * 1000));
    for (const { ask } of calls.filter((call) => call.time === time)) {
      if (ask.of === "together") {
        if (ask.holds && time - read < SUMMARIES.holds) continue;
        read = time;
        seen.graphql += 1;
        seen.points += SUMMARIES.price;
        byName.IssueSummaries = (byName.IssueSummaries ?? 0) + 1;
      } else if (ask.of === "issues") {
        await tracker.runPromise(
          Effect.gen(function* () {
            return yield* (yield* Issues.IssueService)[ask.method](ask.input);
          }),
        ).catch((error) => failed.add(`${ask.method}: ${error.message}`));
      } else {
        // Something may wait on the clock, which no one else moves.
        const tick = setInterval(() => service.runtime.runPromise(TestClock.adjust(1)).catch(() => {}), 20);
        const { ok, error } = await service.call((api) => api[ask.method](ask.input, ask.options));
        clearInterval(tick);
        if (error !== undefined) failed.add(`${ask.method}: ${JSON.stringify(error)}`);
        for (const one of ok?.errors ?? []) failed.add(`${ask.method}: ${JSON.stringify(one)}`);
      }
    }
    // What was begun behind an answer.
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
  await service.dispose();
  await tracker.dispose();
  for (const one of [...unknown].map((name) => `unscripted: ${name}`).concat(...failed)) console.error(one);
  return { ...seen, byName };
};

const show = ({ graphql: asked, points: price, rest, free }) =>
  `${asked + rest + free} (${price} points${rest + free > 0 ? `, REST ${rest}, free ${free}` : ""})`;
const detailed = process.argv.includes("--by-name");
console.log("| One hour | Apps | T3 Code | native before | native now |\n|---|---|---|---|---|");
const rows = await Promise.all(
  Object.entries(PLACES).flatMap(([name, place]) =>
    [1, 2].map(async (apps) => {
      const counts = await Promise.all(["t3", "before", "after"].map((which) => count(place, place[which], apps, 35)));
      const lines = [`| ${name} | ${apps} | ${counts.map(show).join(" | ")} |`];
      if (detailed) lines.push(...counts.map(({ byName }) => `    ${JSON.stringify(byName)}`));
      return lines.join("\n");
    }),
  ),
);
console.log(rows.join("\n"));
