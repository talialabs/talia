// Writes expected/pull_list.json: what the redesigned web app's own code makes of made-up pull
// requests: the search field's qualifiers, a change in the filters menu, the shown groups, and
// the stacks folded in them and those that the links of the threads keep. The groups are shaped by
// refurnish (`refurnish.mjs`), which puts what needs the viewer first and says why.
// Needs `. scripts/upstream-env.sh`, then `node pull_list.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { read as refurnished } from "./refurnish.mjs";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });

// One function or constant cut out of a source file: from its line to the closing one.
const cut = (source, name) => {
  const start = source.search(
    new RegExp(`^(export )?(function ${name}\\b|const ${name}\\b)`, "m"),
  );
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start);
  const end = rest.match(/^\}.*;?$|^[^\n]*;$/m);
  const whole = rest.startsWith("function") || rest.startsWith("export function");
  const close = whole ? rest.match(/^\}$/m) : end;
  return rest.slice(0, close.index + close[0].length).replace(/^export /, "") + "\n";
};
const pick = (path, names, from = read) => {
  const source = from(path);
  return names.map((name) => cut(source, name)).join("\n");
};

const WEBDIR = "apps/web/src/components/pullRequest";
const logic = [
  "const msg = (text, ...said) =>",
  "  typeof text === 'string' ? text : String.raw({ raw: text }, ...said.map((one) => Object.values(one)[0]));",
  "const resolve = (text) => text;",
  "const mSource = (text) => text;",
  "const pullRequestSurfaceId = (entry) => entry.url;",
  "const pullRequestListEntryId = (entry) => entry.url;",
  pick("packages/shared/src/path.ts", ["foldSearchText"]),
  pick("packages/shared/src/pullRequestComposerTrigger.ts", ["foldPullRequestCompletionSearch"]),
  pick("packages/client-runtime/src/state/threadSort.ts", ["toSortableTimestamp"]),
  pick("packages/client-runtime/src/pullRequestListMerge.ts", [
    "compareUpdateTimestamps",
    "sortPullRequestsByRecency",
  ]),
  pick("packages/client-runtime/src/threadPullRequests.ts", [
    "pullRequestAuthorPriority",
    "pullRequestMergeReadinessTier",
  ]),
  pick("packages/contracts/src/pullRequest.ts", ["resolvePullRequestAuthorFilter"]),
  pick(`${WEBDIR}/pullRequestList.logic.ts`, [
    "pullRequestViewerKey",
    "normalize",
    "pullRequestEntryViewer",
    "isAuthoredByViewer",
    "matchesPullRequestQuery",
    "filterPullRequestsByInvolvement",
    "matchesPullRequestFilters",
    "groupPullRequestsByInvolvement",
    "pullRequestEntryKey",
    "partitionPullRequestsWithPriority",
    "scorePullRequestMatch",
    "rankPullRequestMatches",
    "rankPullRequestsByMergeReadiness",
    "rankByTierThenRecency",
    "rankPullRequestsBlockedOnAuthor",
    "rankPullRequestsBlockedOnReviewer",
    "sortPullRequestGroups",
    "clusterPullRequestStacks",
  ]),
  pick(
    `${WEBDIR}/pullRequestList.logic.ts`,
    ["GROUP_LABELS", "NEED_ORDER", "pullRequestNeed", "pullRequestNeedOf", "shapePullRequestGroups",
      "flatGroup", "comparePullRequestsByRecency"],
    refurnished,
  ),
  pick(
    `${WEBDIR}/pullRequestPresentation.tsx`,
    ["pullRequestNeedReason", "pullRequestStateSentence"],
    refurnished,
  ),
  "export { shapePullRequestGroups, pullRequestNeed, pullRequestStateSentence, resolve };",
  pick(`${WEBDIR}/pullRequestListGroups.logic.ts`, ["pullRequestGroups"]),
  pick(`${WEBDIR}/PullRequestStackGroup.tsx`, ["layerRank", "CHAIN_LIMIT", "chainLinks"]),
  pick("packages/client-runtime/src/pullRequestStack.ts", ["savedPullRequestStack"]),
  pick(`${WEBDIR}/pullRequestStackSnapshot.ts`, ["pullRequestStackView"]),
  "export { savedPullRequestStack, pullRequestStackView };",
  "export { pullRequestGroups };",
  "export { clusterPullRequestStacks, layerRank, chainLinks };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pulls-"));
const shared = join(folder, "node_modules/@t3tools/shared");
mkdirSync(shared, { recursive: true });
writeFileSync(
  join(shared, "package.json"),
  JSON.stringify({ type: "module", exports: { "./assistantCitations": "./citations.js" } }),
);
writeFileSync(
  join(shared, "citations.js"),
  "export function splitsSurrogatePair(value, limit) {\n" +
    "  const code = value.charCodeAt(limit - 1);\n" +
    "  return limit < value.length && code >= 0xd800 && code <= 0xdbff;\n}\n",
);
const foldPath = read("packages/shared/src/path.ts");
const latin = ["foldLatinLowercase", "foldLatinDiacritics"]
  .filter((name) => new RegExp(`function ${name}\\b`).test(foldPath))
  .map((name) => cut(foldPath, name))
  .join("\n");
writeFileSync(join(folder, "logic.ts"), `${latin}\n${logic}`);
writeFileSync(join(folder, "query.ts"), read("packages/client-runtime/src/pullRequestQuery.ts"));
const {
  pullRequestGroups,
  shapePullRequestGroups,
  pullRequestNeed,
  pullRequestStateSentence,
  resolve,
  clusterPullRequestStacks,
  layerRank,
  chainLinks,
  savedPullRequestStack,
  pullRequestStackView,
} = await import(join(folder, "logic.ts"));
const query = await import(join(folder, "query.ts"));
rmSync(folder, { recursive: true });

const SEARCHES = [
  "", "lamp", "  lamp   fog  ", "label:bug", "label:bug,docs label:ui", "-label:wip label:\"good first\"",
  "label:\"a, b\",c", "label:bug label:BUG", "label:", "author:mira", "author:@mira", "author:@me",
  "author:me author:@ME", "author:mira author:jonas", "-author:mira", "draft:true", "draft:false",
  "-draft:true", "draft:maybe", "is:draft", "-is:draft", "is:open", "review:approved",
  "review:changes_requested", "review:required", "review:none", "-review:approved", "review:later",
  "status:success", "status:failure", "status:pending", "checks:passing", "-checks:failing",
  "checks:odd", "sort:updated", "repo:harbour/lighthouse lamp", "type:pr", "type:bug", "-type:pr",
  "area:ui,api", "area:ui,team:web", "-team:x", "see /src/a:b", "c:\\temp", "key:/usr/x",
  "\"exact phrase\"", "\"a \\\"quoted\\\" word\"", "\"open", "a\"b", "label:\"open", "label:a\\\"b",
  "label:\"a\\\"", "\"\"", "http://example.invalid/x", "review:approved label:bug fix the lamp",
  "ＬＡＭＰ", "x".repeat(205), `label:${"y".repeat(205)}`,
];
const parses = SEARCHES.map((raw) => {
  const parsed = query.parsePullRequestQuery(raw);
  return {
    raw,
    text: parsed.text,
    filters: parsed.filters,
    namesAuthor: "author" in parsed.filters,
  };
});

const MENUS = [
  {},
  { draft: "hide" },
  { review: "approved", checks: "failing" },
  { author: "jonas", labels: [["bug"]] },
  { author: "me" },
];
const CHANGES = [
  {},
  { draft: "only" },
  { review: "none" },
  { checks: "passing" },
  { author: "mira" },
  { author: "me" },
];
const TYPED = [
  "", "lamp", "draft:true lamp", "author:mira author:jonas", "author:@me review:approved fog",
  "checks:failing label:bug", "\"open draft:true", "lamp is:draft status:success",
];
const changes = [];
for (const typed of TYPED) {
  for (const menu of MENUS) {
    for (const change of CHANGES) {
      for (const reset of [false, true]) {
        const shown = query.pullRequestMenuFilters(query.parsePullRequestQuery(typed).filters, menu);
        const next = reset ? {} : { ...shown, ...change };
        if (reset && Object.keys(change).length > 0) continue;
        const after = query.applyPullRequestFilterChange(typed, menu, next, reset);
        changes.push({ typed, menu, next, reset, query: after.query, filters: after.filters });
      }
    }
  }
}

const row = (number, title, more = {}) => ({
  provider: "github",
  host: "github.com",
  projectId: "p1",
  projectTitle: "Lighthouse",
  repository: "harbour/lighthouse",
  number,
  title,
  url: `https://github.com/harbour/lighthouse/pull/${number}`,
  author: { login: "jonas", name: null, avatarUrl: null },
  headBranch: `topic/${number}`,
  baseBranch: "main",
  state: "open",
  isDraft: false,
  mergeability: "mergeable",
  additions: 10,
  deletions: 2,
  createdAt: "2026-12-01T10:00:00.000Z",
  updatedAt: "2026-12-10T10:00:00.000Z",
  viewerReviewRequested: false,
  labels: [],
  ...more,
});
const by = (login) => ({ login, name: null, avatarUrl: null });
const at = (day, hour = 10) => `2026-12-${String(day).padStart(2, "0")}T${hour}:00:00.000Z`;
const bug = { name: "Bug", color: "d73a4a" };
const docs = { name: "docs", color: null };
const ROWS = [
  row(1, "Keep the lamp lit through a power cut", {
    author: by("mira"), checksState: "passing", reviewDecision: "approved", updatedAt: at(20),
    createdAt: at(2), labels: [bug],
  }),
  row(2, "Fog signal starts too late", {
    author: by("Mira"), checksState: "failing", updatedAt: at(19), createdAt: at(9),
    additions: 300, deletions: 40,
  }),
  row(3, "Tide tables: one day off in leap years", {
    viewerReviewRequested: true, checksState: "passing", updatedAt: at(21), createdAt: at(5),
    additions: 0, deletions: 0, labels: [docs, bug],
  }),
  row(4, "Draft of the new chart", { isDraft: true, updatedAt: at(22), createdAt: at(8) }),
  row(5, "Say which buoy stopped answering", {
    viewerReviewRequested: true, reviewDecision: "changes-requested", updatedAt: at(12),
    createdAt: at(12), additions: 1, deletions: 0,
  }),
  row(6, "Rebuild the harbour map", {
    mergeability: "conflicting", updatedAt: at(23), createdAt: at(1), additions: 900,
    deletions: 800, author: by("ada"), headBranch: "topic/lamp-map",
  }),
  row(7, "Old lamp schedule", { state: "merged", updatedAt: at(3), createdAt: at(1) }),
  row(8, "Closed without merging", { state: "closed", updatedAt: at(4), createdAt: at(3) }),
  row(9, "A lamp for the pier", {
    author: null, updatedAt: at(18), createdAt: at(18), additions: 0, deletions: 0,
  }),
  row(10, "Lamp", {
    author: by("mira"), isDraft: true, updatedAt: at(2), createdAt: at(2), checksState: "pending",
  }),
  row(11, "Weather client update", {
    host: "gitlab.example", repository: "harbour/weather", provider: "gitlab",
    url: "https://gitlab.example/harbour/weather/-/merge_requests/11", author: by("ada"),
    checksState: "passing", reviewDecision: "review-required", updatedAt: at(11),
    createdAt: at(11), viewer: "ada", labels: [{ name: "UI ", color: "0366d6" }],
  }),
];
const PROVIDERS = [
  { host: "github.com", kind: "github", searchesOnHost: true, configured: true, detail: null },
  { host: "gitlab.example", kind: "gitlab", searchesOnHost: false, configured: true, detail: null },
];
const VIEWERS = { "github.com": "Mira", "gitlab.example": "someone" };
const FILTERS = [
  {},
  { involvement: "reviewing" },
  { involvement: "authored" },
  { draft: "only" },
  { draft: "hide" },
  { review: "none" },
  { review: "approved" },
  { checks: "passing" },
  { checks: "failing" },
  { author: "me" },
  { author: "ADA" },
  { labels: ["bug"] },
  { labels: ["bug", "docs"] },
  { labels: ["ui"] },
];
const SORTS = ["ready", "blocked", "updated", "newest", "oldest", "largest", "smallest"];
const lists = [];
const run = (filter, typedRaw, { searched, partitions }) => {
  const involvement = filter.involvement ?? "all";
  const typed = query.parsePullRequestQuery(typedRaw);
  const menu = {
    ...(filter.draft ? { draft: filter.draft } : {}),
    ...(filter.review ? { review: filter.review } : {}),
    ...(filter.checks ? { checks: filter.checks } : {}),
    ...(filter.author ? { author: filter.author } : {}),
    ...(filter.labels ? { labels: filter.labels.map((label) => [label]) } : {}),
  };
  const localFilters = query.combinePullRequestFilters(menu, typed.filters);
  // A search of the host answers with some rows; the list without it holds them all.
  const known = typed.text && searched ? ROWS.filter((entry) => entry.number % 3 === 0) : ROWS;
  const own = ROWS.filter((entry) => entry.author?.login.toLowerCase() === "mira");
  const asked = ROWS.filter((entry) => entry.viewerReviewRequested || entry.number === 1);
  const extra = row(12, "Older than the first page", { author: by("mira"), updatedAt: at(1) });
  const wanted = partitions && involvement === "all" && typedRaw.length === 0;
  const grouped = pullRequestGroups({
    known,
    baseline: typed.filters.checks === undefined ? ROWS : undefined,
    providers: PROVIDERS,
    viewers: VIEWERS,
    involvement,
    localFilters,
    hasLocalFilters: Object.keys(localFilters).length > 0,
    text: typed.text,
    answeredLocally: searched,
    baselineEmpty: false,
    held: undefined,
    authored: wanted ? [...own, extra] : undefined,
    reviewing: wanted ? asked : undefined,
    partitionsWanted: wanted,
  }).groups;
  const shown = shapePullRequestGroups(grouped, {
    sort: filter.sort ?? "ready",
    searchText: typed.text,
    hasMeasuredSize: (entry) => entry.additions + entry.deletions > 0,
    involvement,
    viewers: VIEWERS,
  });
  lists.push({
    filter: { involvement, state: "open", ...filter },
    typed: typedRaw,
    searched,
    partitions: wanted ? { authored: [...own, extra], reviewing: asked } : null,
    known: known.map((entry) => entry.number),
    groups: shown.map((group) => [
      group.key, group.label, group.entries.map((entry) => entry.number),
    ]),
  });
};
for (const filter of FILTERS) {
  for (const sort of SORTS) {
    run({ ...filter, sort }, "", { searched: false, partitions: false });
  }
  run(filter, "", { searched: false, partitions: true });
  for (const typed of ["lamp", "#1", "fog signal", "mira", "lighthouse lamp", "checks:passing"]) {
    run(filter, typed, { searched: false, partitions: false });
    run(filter, typed, { searched: true, partitions: false });
  }
}
for (const sort of SORTS) {
  run({ sort }, "", { searched: false, partitions: true });
  run({ sort, involvement: "authored" }, "lamp", { searched: true, partitions: false });
}

// Every way a pull request can stand, as the viewer's own and as another's, and the sentence for it.
const standing = [];
for (const state of ["open", "merged", "closed"]) {
  for (const isDraft of [false, true]) {
    for (const mergeability of ["mergeable", "conflicting", "unknown"]) {
      for (const reviewDecision of [undefined, "approved", "changes-requested", "review-required"]) {
        for (const checksState of [undefined, "passing", "failing", "pending"]) {
          for (const [author, viewerReviewRequested] of [["mira", false], ["ada", false], ["ada", true]]) {
            const one = { state, isDraft, mergeability, reviewDecision, checksState,
              author: { login: author }, viewerReviewRequested, baseBranch: "main" };
            const need = pullRequestNeed(one, "mira");
            standing.push({
              row: one,
              need: need?.kind ?? null,
              sentence: pullRequestStateSentence(one, need, resolve),
            });
          }
        }
      }
    }
  }
}

// Lists with layers of stacks among their rows, and how the web app folds them.
const layer = (number, position, more = {}, stack = 3) =>
  row(number, `Layer ${number}`, { stack: { number: stack, position, size: 6, base: "main" }, ...more });
const STACKED = [
  [],
  [layer(21, 1), row(1, "Alone")],
  [row(1, "Alone"), layer(22, 2, { isDraft: true }), row(2, "Between"), layer(21, 1)],
  [layer(21, 1, { state: "merged" }), layer(22, 2, { viewerReviewRequested: true })],
  [layer(23, 3, { checksState: "pending" }), layer(21, 1), layer(31, 1, {}, 4), layer(22, 2),
    layer(32, 2, { reviewDecision: "review-required" }, 4), layer(24, 4)],
  [layer(21, 1), layer(22, 2), layer(23, 3, { checksState: "failing" }), layer(24, 4),
    layer(25, 5), layer(26, 6)],
  [layer(21, 1), layer(22, 2), layer(23, 3, { checksState: "pending" }), layer(24, 4),
    layer(25, 5)],
  [layer(21, 1, { reviewDecision: "changes-requested" }), layer(22, 2, { isDraft: true }),
    layer(23, 3, { isDraft: true, mergeability: "conflicting" }), layer(24, 4), layer(25, 5)],
  [layer(21, 1), layer(22, 2, { repository: "harbour/weather" }),
    layer(23, 3, { host: "gitlab.example" }), layer(24, 2, {}, 5)],
];
const stacks = STACKED.map((rows) => ({
  rows,
  ranks: rows.map(layerRank),
  items: clusterPullRequestStacks(rows).map((item) => {
    if (item.kind === "row") return { row: item.entry.number };
    const worst = item.entries.reduce((a, b) => (layerRank(b) < layerRank(a) ? b : a));
    return {
      layers: item.entries.map((entry) => entry.number),
      worst: worst.number,
      chain: chainLinks(item.entries, worst).map(({ entry, hidden }) =>
        entry === null ? { hidden } : { number: entry.number },
      ),
    };
  }),
}));

// Links of threads, and the stack they keep of a pull request.
const link = (number, layers, more = {}) => ({
  host: "github.com", repository: "Harbour/Lighthouse", number,
  url: `https://github.com/Harbour/Lighthouse/pull/${number}`, source: "agent",
  linkedAt: "2026-12-01T08:00:00.000Z", snapshot: null,
  stack: layers === null ? null : {
    kind: "native", id: "s7", number: 7, url: "https://github.com/Harbour/Lighthouse/stacks/7",
    base: "main",
    layers: layers.map((one) => ({ number: one, headBranch: `work/${one}`, state: "open" })),
  },
  ...more,
});
const told = (title, syncedAt, isDraft = false) =>
  ({ snapshot: { title, state: "open", isDraft, headBranch: "h", baseBranch: "main", syncedAt } });
const LINKS = [
  [],
  [link(42, null)],
  [link(42, [42, 43, 45])],
  [link(42, [42, 43, 45], told("Horn", "2026-12-02T08:00:00.000Z")),
    link(43, null, { ...told("Tones", "2026-12-01T09:00:00.000Z", true) })],
  // A newer link without a stack takes it away, from its own pull request only.
  [link(42, [42, 43], told("Horn", "2026-12-02T08:00:00.000Z")),
    link(42, null, told("Horn!", "2026-12-03T08:00:00.000Z"))],
  // A newer neighbour knows of one more layer.
  [link(43, [42, 43], told("Tones", "2026-12-02T08:00:00.000Z")),
    link(42, [42, 43, 45], told("Horn", "2026-12-04T08:00:00.000Z"))],
  [link(42, [42, 43], { source: "stack-dismissed" })],
  [link(42, [42, 43]), link(42, null, { source: "stack-dismissed", linkedAt: "2026-12-05T08:00:00.000Z" })],
  // Two of the same moment, and one whose stack is without itself.
  [link(42, [42, 43]), link(43, [43, 42])],
  [link(42, [43, 45])],
  [link(42, [42, 43], { host: "GitHub.com", repository: "harbour/lighthouse", ...told("", null) })],
];
const saved = LINKS.flatMap((links) =>
  [
    ["github.com", "Harbour/Lighthouse", 42], ["github.com", "Harbour/Lighthouse", 43],
    ["github.com", "Harbour/Lighthouse", 45], ["github.com", "harbour/LIGHTHOUSE", 42],
    ["code.example", "Harbour/Lighthouse", 42], ["github.com", "Harbour/Weather", 42],
  ].map(([host, repository, number]) => {
    const found = savedPullRequestStack(links, { projectId: "p1", host, repository, number });
    return {
      links, host, repository, number,
      found: found && {
        number: found.number,
        base: found.base,
        layers: found.layers.map((one) =>
          [one.number, one.title || one.headBranch, one.isDraft ?? false, one.headBranch, one.state]),
      },
    };
  }),
);
// The host's answer (by its number; "none": it has not answered) beside the kept stack.
const views = ["none", null, 1].flatMap((answered) =>
  [false, true].flatMap((failed) =>
    [false, true].flatMap((loading) =>
      [null, 2].map((kept) => {
        const stack = (number) => (number === null ? null : { number });
        const view = pullRequestStackView(
          {
            data: answered === "none" ? null : stack(answered),
            isSuccess: answered !== "none" && !failed,
            isPending: loading,
            error: failed ? "no answer" : null,
          },
          stack(kept),
        );
        return { answered, failed, loading, saved: kept, view: [view.data?.number ?? null, view.notice] };
      }),
    ),
  ),
);

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_list.json", import.meta.url),
  `${JSON.stringify({ rows: ROWS, providers: PROVIDERS, viewers: VIEWERS, parses, changes, lists, stacks, saved, views, standing })}\n`,
);
console.log(parses.length, changes.length, lists.length, stacks.length, saved.length, views.length, standing.length);
