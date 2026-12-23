// Writes expected/mentions.json: the threads the redesigned web app's `@` and `#` menus offer, in
// order, from its own `matchComposerThreadItems`, and the machines `@` offers, from
// `matchComposerEnvironmentItems` and `linkedEnvironmentNames`. Needs `. scripts/upstream-env.sh`, then
// `node mentions.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const HOUR = 3_600_000;
const NOW = Date.parse("2026-03-01T12:00:00.000Z");

// Invented threads of one project; `open` is the one whose message is written.
const thread = (id, title, hours, more = {}) => ({ id, title, hours, ...more });
const threads = [
  thread("open", "Signal tower plan", 0),
  thread("t1", "Fix the fog signal", 3, { branch: "feat/fog-signal" }),
  thread("t2", "Signal log rotation", 2),
  thread("t3", "Chart the new buoys", 1),
  thread("t4", "Tide tables for spring", 30),
  thread("t5", "Signal", 900, { settled: true }),
  thread("sub", "Signal subagent", 1, { relation: "subagent" }),
  thread("gone", "Signal that moved away", 1, { departed: true }),
  thread("handed", "Signal work handed here", 1, { delegated: true }),
  thread("side", "Signal side question", 4, { side: "open", wrote: true }),
  thread("blank", "Signal side unused", 4, { side: "open" }),
  thread("other", "Signal side of another", 4, { side: "t1", wrote: true }),
  thread("t6", "Nightly check of the lamp", 5),
  thread("t7", "Settle the thread list", 6),
  thread("t8", "New harbour crane", 7),
];
const QUERIES = ["", "s", "sig", "signal", "Signal log", "fog", "new", "buoy", "lamp", "sginal", "zz", "tide tables", '"signal log"'];

const dir = mkdtempSync(join(tmpdir(), "mentions-"));
try {
  const whole = (source, name) => {
    const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
    if (!found) throw new Error(`no function ${name}`);
    return found[0];
  };
  const prefix = read("packages/shared/src/git.ts").match(/^export const WORKTREE_BRANCH_PREFIX = .*$/m)[0];
  const cut = whole(read("packages/shared/src/String.ts"), "graphemeCutIndex");
  writeFileSync(
    join(dir, "ranking.ts"),
    read("packages/shared/src/paletteSearch.ts")
      .replace(/^import .*"\.\/git\.ts";$/m, prefix.replace("export ", ""))
      .replace(/^import .*"\.\/String\.ts";$/m, cut.replace("export ", "")),
  );
  const contracts = read("packages/contracts/src/orchestrationV2.ts");
  const listed = contracts.match(/^export const isListedThreadLineage = [\s\S]*?;\n/m)[0];
  const items = read("packages/client-runtime/src/composerThreadItems.ts")
    .replace(/^import[\s\S]*?from "[^"]+";\n/gm, "")
    .replace(/^/, [
      'import { foldSearchQuery, rankSearchItems, scoreThreadSearch } from "./ranking.ts";',
      "const mSource = (text) => text; const msg = (text) => (Array.isArray(text) ? text[0] : () => text);",
      'const fileBasename = (path) => path.split("/").pop();',
      listed.replace("export ", ""),
      "",
    ].join("\n"));
  writeFileSync(join(dir, "items.ts"), items);
  const { matchComposerThreadItems, matchComposerEnvironmentItems } = await import(join(dir, "items.ts"));
  const requests = read("packages/client-runtime/src/linkRequest.ts");
  writeFileSync(
    join(dir, "links.ts"),
    [whole(requests, "linkedEnvironmentNames"), requests.match(/^const linkName = [\s\S]*?;\n/m)[0]].join("\n"),
  );
  const { linkedEnvironmentNames } = await import(join(dir, "links.ts"));

  const at = (hours) => new Date(NOW - hours * HOUR).toISOString();
  const shells = threads.map((one) => ({
    id: one.id,
    environmentId: "here",
    title: one.title,
    branch: one.branch ?? null,
    updatedAt: at(one.hours),
    latestUserMessageAt: one.wrote || !one.side ? at(one.hours) : null,
    archivedAt: null,
    delegatedFrom: one.delegated ? { threadId: "t1" } : null,
    handoff: one.departed ? { state: "departed" } : undefined,
    lineage: {
      relationshipToParent: one.relation ?? null,
      parentThreadId: one.side ?? null,
      sideChat: one.side ? true : undefined,
    },
    settled: one.settled ?? false,
  }));
  const threadOpens = {
    subject: (shell) => ({
      id: shell.id,
      title: shell.title,
      branch: shell.branch,
      projectTitle: "Lighthouse",
      environmentLabel: null,
      pullRequests: [],
      activityAt: shell.latestUserMessageAt === null ? null : Date.parse(shell.latestUserMessageAt),
      opens: null,
      ...(shell.settled ? { settled: true } : {}),
    }),
  };
  const cases = [];
  for (const query of QUERIES) {
    for (const recent of [false, true]) {
      const found = matchComposerThreadItems(
        {
          shells,
          environmentId: "here",
          linkedEnvironments: new Map(),
          excludeThreadId: "open",
          query,
          allowEmptyQuery: recent,
          now: NOW,
          threadOpens,
          describe: () => "Lighthouse",
        },
        (text) => text,
      );
      cases.push({ query, recent, ids: found.map((one) => one.thread.threadId) });
    }
  }
  // Invented machines: the ones this device is paired with, and the server's links.
  const paired = [["here", "Lighthouse desk"], ["p1", "Harbour box"], ["p2", "Keeper's laptop"]];
  const links = [
    { environmentId: "l1", label: "Build box" },
    { environmentId: "p1", label: "Old name of harbour" },
    { environmentId: "l2", label: "Buoy tender" },
    { environmentId: "l1", label: "Build box again" },
    { environmentId: "here", label: "Myself over a link" },
  ];
  const environments = paired.map(([environmentId, label]) => ({ environmentId, label, machine: "server" }));
  const linkedEnvironments = linkedEnvironmentNames({ links, environments });
  const machines = ["", "b", "box", "BOX", "harbour", "old name", "keeper", "lighthouse", "buoy  tender", "again", "zz", '"box"'].map(
    (query) => {
      const found = matchComposerEnvironmentItems(
        { environments, linkedEnvironments, environmentId: "here", query },
        (text) => text,
      );
      return { query, ids: found.map((one) => one.environmentId), labels: found.map((one) => one.label) };
    },
  );
  mkdirSync("expected", { recursive: true });
  writeFileSync("expected/mentions.json", `${JSON.stringify({ now: NOW, threads, cases, paired, links: { links }, machines })}\n`);
  console.log(`${cases.length} cases, ${cases.filter((one) => one.ids.length).length} with threads`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
