// Writes expected/pull-mentions.json: which pull requests the redesigned web app's `#` menu lists,
// in order, from its own `composerPullRequestMatches.ts` and ranking, and the chip a chosen one
// becomes, from its own `buildPullRequestReferenceContext`. Made-up pull requests.
// Needs `. scripts/upstream-env.sh`, then `node pull-mentions.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8", maxBuffer: 1 << 28 });
// The modules that are run where they lie have to have the web app's text.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  "packages/client-runtime/src/sourceControlClients.ts",
  "packages/client-runtime/src/composerEditor/inlineContextReferences.ts",
  "packages/shared/src/composerContextReferences.ts", "packages/shared/src/String.ts",
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const at = (path) => pathToFileURL(join(upstream, path)).href;

/** The top-level declarations of these names, cut out of a file of the web app. */
const cut = (source, names) =>
  names
    .map((name) => {
      const found = source.match(
        new RegExp(`^(?:export )?(?:function ${name}\\b[\\s\\S]*?\\n}\\n|const ${name}\\b[^\\n]*;\\n)`, "m"),
      );
      if (found === null) throw new Error(`not found: ${name}`);
      return found[0].replace(/^(?!export)/, "export ");
    })
    .join("\n");

const dir = mkdtempSync(join(tmpdir(), "pull-mentions-"));
try {
  writeFileSync(join(dir, "path.ts"), read("packages/shared/src/path.ts"));
  const fold = cut(read("packages/shared/src/pullRequestComposerTrigger.ts"), ["foldPullRequestCompletionSearch"]);
  writeFileSync(join(dir, "fold.ts"), `import { foldSearchText } from "./path.ts";\n${fold}`);
  writeFileSync(
    join(dir, "matches.ts"),
    [
      'import { foldPullRequestCompletionSearch } from "./fold.ts";',
      'const visibleThreadPullRequests = (links) => links.filter((link) => link.source !== "stack-dismissed");',
      read("packages/shared/src/composerPullRequestMatches.ts").replace(/^import[\s\S]*?from "[^"]+";\n/gm, ""),
    ].join("\n"),
  );
  const list = read("apps/web/src/components/pullRequest/pullRequestList.logic.ts");
  const sorting = read("packages/client-runtime/src/state/threadSort.ts");
  const merge = read("packages/client-runtime/src/pullRequestListMerge.ts");
  writeFileSync(
    join(dir, "rank.ts"),
    [
      'import { foldPullRequestCompletionSearch } from "./fold.ts";',
      cut(sorting, ["toSortableTimestamp"]),
      cut(merge, ["compareUpdateTimestamps"]),
      cut(list, ["matchesPullRequestQuery", "scorePullRequestMatch", "rankPullRequestMatches"]),
    ].join("\n"),
  );
  const logic = read("apps/web/src/components/pullRequest/pullRequestDetail.logic.ts");
  writeFileSync(
    join(dir, "logic.ts"),
    [
      `import { sourceControlClients } from "${at("packages/client-runtime/src/sourceControlClients.ts")}";`,
      `import { graphemeCutIndex, trimCutPrefix } from "${at("packages/shared/src/String.ts")}";`,
      cut(logic, ["FINDING_BODY_MAX_LENGTH", "bounded", "boundedField", "terminologyForUrl",
        "pullRequestContextComment", "buildPullRequestReferenceContext"]),
    ].join("\n"),
  );
  const load = (name) => import(pathToFileURL(join(dir, name)).href);
  const { composerPullRequestsFromLinks, filterComposerPullRequestMatches, withLinkedComposerPullRequestsFirst } =
    await load("matches.ts");
  const { matchesPullRequestQuery, rankPullRequestMatches } = await load("rank.ts");
  const { buildPullRequestReferenceContext } = await load("logic.ts");
  const { toKindScopedComposerContextId, sanitizeComposerContextLabel } =
    await import(at("packages/shared/src/composerContextReferences.ts"));
  const { formatInlineContextReference } =
    await import(at("packages/client-runtime/src/composerEditor/inlineContextReferences.ts"));

  const HOUR = 3_600_000;
  const NOW = Date.parse("2026-03-01T12:00:00.000Z");
  const when = (hours) => new Date(NOW - hours * HOUR).toISOString();
  const pull = (number, title, hours, more = {}) => ({
    projectId: "p1",
    host: "github.com",
    repository: "harbour/lighthouse",
    number,
    title,
    url: `https://github.com/${more.repository ?? "harbour/lighthouse"}/pull/${number}`,
    headBranch: `work/${number}`,
    baseBranch: "main",
    state: "open",
    isDraft: false,
    updatedAt: when(hours),
    author: { login: "keeper" },
    ...more,
  });
  const entries = [
    pull(1, "Light the lamp", 50),
    pull(2, "Fog signal log", 4, { headBranch: "feat/fog" }),
    pull(12, "Signal rotation", 30, { state: "merged" }),
    pull(21, "Chart the buoys", 2, { isDraft: true }),
    pull(102, "Tide tables", 1, { author: { login: "signalman" } }),
    pull(112, "SIGNAL", 70, { state: "closed" }),
    pull(120, "Ölfeuer für den Turm", 3),
    pull(5, "Signal of another repository", 1, { repository: "harbour/buoys" }),
    pull(6, "Signal of another project", 1, { projectId: "p2" }),
    pull(7, "Repository in other letters", 9, { repository: " Harbour/Lighthouse " }),
    ...Array.from({ length: 14 }, (_, n) => pull(300 + n, `Signal chore ${n}`, 100 + n)),
  ];
  const snapshot = (title, more = {}) => ({
    title, state: "open", isDraft: false, headBranch: "linked/head", baseBranch: "release", ...more,
  });
  const link = (number, more = {}) => ({
    host: "github.com",
    repository: "harbour/lighthouse",
    number,
    url: `https://github.com/${more.repository ?? "harbour/lighthouse"}/pull/${number}`,
    source: "manual",
    linkedAt: when(200),
    snapshot: snapshot(`Linked ${number}`),
    ...more,
  });
  const links = [
    link(12, { snapshot: snapshot("Signal rotation, as linked", { updatedAt: when(30) }) }),
    link(2000, { snapshot: snapshot("Linked signal from long ago") }),
    link(88, { repository: "harbour/ropes", snapshot: snapshot("Signal rope", { updatedAt: when(1) }) }),
    link(1, { snapshot: snapshot("Light the lamp", { updatedAt: when(50) }) }),
    link(41, { source: "stack-dismissed" }),
    link(42, { snapshot: null }),
  ];
  const linked = composerPullRequestsFromLinks(links, "p1");
  const keyOf = (entry) => `${entry.host}/${entry.repository.trim().toLowerCase()}#${entry.number}`;
  const exact = pull(9000, "Far back", 900, { state: "merged" });
  const QUERIES = ["", "1", "2", "12", "012", "0", "9000", "88", "4", "signal", "Signal", "fog", "keeper", "signalman",
    "buoys", "tide tables", "ölfeuer", "olfeuer", "release", "lighthouse", "rope", "linked", "zz", "chore", "work/1", "lamp light"];
  const cases = [];
  for (const searchesOnHost of [false, true]) {
    for (const query of QUERIES) {
      const found = /^\d*$/u.test(query)
        ? filterComposerPullRequestMatches({
            keyOf, linked, projectId: "p1", repository: "harbour/lighthouse", query, limit: 12,
            entries: query === "9000" ? [exact, ...entries] : entries,
          })
        : withLinkedComposerPullRequestsFirst({
            keyOf, linked, query, limit: 12,
            matches: rankPullRequestMatches(
              entries.filter(
                (entry) =>
                  entry.projectId === "p1" &&
                  entry.repository.trim().toLowerCase() === "harbour/lighthouse" &&
                  (searchesOnHost || matchesPullRequestQuery(entry, query)),
              ),
              query,
            ),
          });
      cases.push({ query, searchesOnHost, keys: found.map(keyOf) });
    }
  }
  const chips = [
    entries[0],
    entries[2],
    pull(3, "  Two   spaces\nand [brackets] ` ticks", 1, { isDraft: true, headBranch: "lamp  wick" }),
    pull(4, "x".repeat(1200), 1, { url: "https://gitlab.com/harbour/lighthouse/-/merge_requests/4", state: "closed" }),
  ].map((entry) => {
    const comment = buildPullRequestReferenceContext(entry);
    const reference = {
      kind: "review-comment",
      contextId: toKindScopedComposerContextId("review-comment", comment.id),
      label: sanitizeComposerContextLabel(`#${entry.number}`, "review-comment"),
    };
    return {
      entry,
      link: formatInlineContextReference(reference),
      record: {
        contextId: reference.contextId, label: reference.label, sectionId: comment.sectionId,
        sectionTitle: comment.sectionTitle, filePath: comment.filePath,
        rangeLabel: comment.rangeLabel, text: comment.text, pullRequest: comment.pullRequest,
      },
    };
  });
  mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
  writeFileSync(
    join(import.meta.dirname, "expected/pull-mentions.json"),
    `${JSON.stringify({ entries, links, exact, cases, chips })}\n`,
  );
  console.log(`${cases.length} cases, ${cases.filter((one) => one.keys.length).length} with rows`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
