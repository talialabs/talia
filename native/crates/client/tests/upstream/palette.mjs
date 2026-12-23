// Writes expected/palette.json: what the redesigned web app's command palette lists for a query,
// group by group, from its own code. Needs `. scripts/upstream-env.sh`, then `node palette.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const NOW = Date.parse("2026-03-01T12:00:00.000Z");

// Invented choices. An action's first term is its name.
const actions = [
  ["New thread in Lighthouse", "new thread", "chat", "create", "draft"],
  ["New thread in...", "new thread", "project", "pick", "choose", "select"],
  ["Pin thread"],
  ["Settle thread"],
  ["Archive thread"],
  ["Add project", "add project", "folder", "directory", "browse", "clone", "remote", "repository", "repo", "git", "url", "environment"],
  ["Change appearance", "change appearance", "light", "dark", "system", "black chrome", "mode", "toggle"],
  ["Open settings", "settings", "preferences", "configuration", "keybindings"],
  ["Project settings", "project", "settings", "name", "icon", "scripts", "model", "workspace", "grouping", "checkout", "remove", "t3.json"],
].map(([name, ...keywords], at) => ({ id: `a${at}`, terms: [name, ...keywords] }));

const nested = [
  "New thread in Lighthouse ",
  "New thread in Tide tables",
  "Change appearance: Dark",
  "Change appearance: System",
].map((name, at) => ({ id: `n${at}`, terms: [name.trim()] }));

const thread = (id, title, project, age, more = {}) => ({
  id,
  title,
  project,
  branch: more.branch ?? null,
  activityAt: NOW - age,
  opens: more.opens ?? null,
  pinned: more.pinned ?? false,
  settled: more.settled ?? false,
  automated: more.automated ?? false,
  secondary: more.secondary ?? false,
});

const threads = [
  thread("t0", "Fix the fog signal", "Lighthouse", HOUR, { branch: "feat/fog-signal", secondary: true }),
  thread("t1", "Light rotation is uneven", "Lighthouse", 2 * HOUR),
  thread("t2", "Chart the new buoys", "Harbour", DAY, { branch: "t3/buoy-chart" }),
  thread("t3", "Tide tables for spring", "Tide tables", 3 * DAY, { pinned: true }),
  thread("t4", "Signal log rotation", "Harbour", 9 * DAY, {
    opens: { openedAt: NOW - HOUR, score: 6, picks: [{ query: "sig", at: NOW - HOUR }] },
  }),
  thread("t5", "Signal", "Harbour", 40 * DAY, { settled: true }),
  thread("t6", "Nightly check of the lamp", "Lighthouse", HOUR, { automated: true }),
  thread("t7", "Settle the thread list", "Lighthouse", 5 * DAY),
  thread("t8", "New harbour crane", "Harbour", 6 * DAY),
  thread("t9", "Appearance of the chart", "Harbour", 30 * DAY),
  ...Array.from({ length: 24 }, (_, at) =>
    thread(`m${at}`, `Mooring ${at + 1}`, "Harbour", (at + 1) * HOUR),
  ),
];

const projects = [
  ["p0", "Lighthouse", "/home/keeper/work/lighthouse"],
  ["p1", "Harbour", "/srv/harbour"],
  ["p2", "Tide tables", "/Users/keeper/code/tides"],
  ["p3", "Signals", "C:\\Users\\keeper\\src\\signals"],
].map(([id, title, root]) => ({ id, title, root }));

const settings = ["Appearance", "Providers", "Threads", "Scheduled"].map((name, at) => ({
  id: `s${at}`,
  terms: [name, "settings"],
}));

// In the order the search answers them.
const messages = [
  { thread: "t2", source: "user", quality: 1.25, hits: 1 },
  { thread: "t5", source: "assistant", quality: 1.25, hits: 3 },
  { thread: "t1", source: "user", quality: 1, hits: 2 },
  { thread: "t4", source: "assistant", quality: 1, hits: 9 },
  { thread: "t3", source: "user", quality: 0.3, hits: 1 },
  ...Array.from({ length: 12 }, (_, at) => ({ thread: `m${at}`, source: "assistant", quality: 1, hits: 1 })),
];

const QUERIES = [
  "s", "se", "set", "sett", "settle", "settings", "signal", "sig", "Signal", "\"signal log\"",
  "fog signal", "signal fog", "new", "new thread", "new thread in", "new harbour", "thread",
  "pin", "dark", "pr", "git", "repo", "mode", "toggle", "light", "lighthouse", "harbour",
  "tide", "tides", "mooring", "mooring 2", "chart", "buoy", "feat/fog", "buoy-chart",
  "apearance", "sginal", "lihgt", "keeper", "srv", "the", "of the", "add", "url", "zz",
  ">", ">s", ">new", ">signal", "scheduled", "providers", "appearance", "nightly", "lamp",
];
// Queries that the messages answer; the others have no hits.
const WITH_MESSAGES = ["signal", "sig", "chart", "harbour", "the", "mooring"];

const dir = mkdtempSync(join(tmpdir(), "palette-"));
try {
  const functionOf = (source, name) => {
    const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
    if (!found) throw new Error(`no function ${name}`);
    return found[0];
  };
  const prefix = read("packages/shared/src/git.ts").match(/^export const WORKTREE_BRANCH_PREFIX = .*$/m)[0];
  const cut = functionOf(read("packages/shared/src/String.ts"), "graphemeCutIndex");
  const ranking = read("packages/shared/src/paletteSearch.ts")
    .replace(/^import .*"\.\/git\.ts";$/m, prefix.replace("export ", ""))
    .replace(/^import .*"\.\/String\.ts";$/m, cut.replace("export ", ""));
  writeFileSync(join(dir, "ranking.ts"), ranking);
  const logic = read("apps/web/src/components/CommandPalette.logic.ts");
  writeFileSync(
    join(dir, "logic.ts"),
    [
      `import { foldSearchQuery, isMessagePhraseMatch, isWholeNameMatch, PALETTE_SECONDARY_LIMIT,`,
      `  PALETTE_THREAD_LIMIT, projectSearchPathTerm, rankSearchGroups, scoreSearchTerms,`,
      `  scoreThreadSearch } from "./ranking.ts";`,
      `const msg = (text) => text; const mSource = (text) => text;`,
      functionOf(logic, "rankPaletteItem"),
      functionOf(logic, "scorePaletteItem"),
      functionOf(logic, "filterCommandPaletteGroups"),
      `export { projectSearchPathTerm };`,
    ].join("\n"),
  );
  const Ranking = await import(join(dir, "ranking.ts"));
  const { filterCommandPaletteGroups } = await import(join(dir, "logic.ts"));

  const item = (id, searchTerms, more = {}) => ({ kind: "action", value: id, searchTerms, title: searchTerms[0], ...more });
  const subjectOf = (one) => ({
    id: one.id,
    title: one.title,
    branch: one.branch,
    projectTitle: one.project,
    environmentLabel: null,
    pullRequests: [],
    activityAt: one.activityAt,
    opens: one.opens,
    ...(one.automated ? { untouchedAutomated: true } : {}),
    ...(one.settled ? { settled: true } : {}),
    ...(one.pinned ? { pinned: true } : {}),
  });
  const threadItems = threads.map((one) =>
    item(one.id, [one.title], {
      title: one.title,
      threadSearch: subjectOf(one),
      ...(one.secondary ? { secondary: true } : {}),
    }),
  );
  const projectItems = projects.map((one) => {
    const path = Ranking.projectSearchPathTerm(one.root);
    return item(one.id, [one.title, one.title, ...(path ? [path] : [])]);
  });
  const settingsItems = settings.map((one) => item(one.id, one.terms));

  const cases = QUERIES.map((query) => {
    const hits = WITH_MESSAGES.includes(query) ? messages : [];
    const ranked = Ranking.rankMessageMatches(
      hits,
      (hit) => threadItems.find((one) => one.value === hit.thread)?.threadSearch,
      Ranking.foldSearchQuery(query),
      NOW,
      { withoutTitleMatches: true },
    ).slice(0, Ranking.PALETTE_MESSAGE_LIMIT);
    const groups = filterCommandPaletteGroups({
      activeGroups: [{ value: "actions", label: "Actions", items: actions.map((one) => item(one.id, one.terms)) }],
      query,
      isInSubmenu: false,
      allOptions: { rootGroups: [], nestedItems: nested.map((one) => item(one.id, one.terms)) },
      projectSearchItems: projectItems,
      settingsSearchItems: settingsItems,
      threadSearchItems: threadItems,
      threadMessageItems: ranked.map((hit) => ({
        ...threadItems.find((one) => one.value === hit.thread),
        threadContentMatch: { quality: hit.quality, query: query.trim(), source: hit.source, snippet: "" },
      })),
      now: NOW,
    });
    return {
      query,
      messages: hits.length > 0,
      groups: groups.map((group) => [group.value, group.items.map((one) => one.value)]),
    };
  });

  const roots = [
    ...projects.map((one) => one.root),
    "/", "/root/x", "/var/home/keeper/a/b", "/mnt/c/Users/keeper/a", "D:\\work\\a\\", "/home/keeper", "relative/dir",
  ];
  const paths = roots.map((root) => [root, Ranking.projectSearchPathTerm(root)]);

  mkdirSync("expected", { recursive: true });
  writeFileSync(
    "expected/palette.json",
    `${JSON.stringify({ now: NOW, actions, nested, threads, projects, settings, hits: messages, cases, paths })}\n`,
  );
  console.log(`${cases.length} queries, ${cases.filter((one) => one.groups.length).length} with rows`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
