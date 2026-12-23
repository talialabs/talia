// Writes expected/row-layout.json: how the web app's own code arranges made-up thread row layouts
// and picks the lines of a hover card's pull requests. Needs `. scripts/upstream-env.sh`, then
// `node row-layout.mjs`.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const runtime = "packages/client-runtime/src";
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  `${runtime}/threadRowLayout.ts`, `${runtime}/threadPullRequests.ts`,
  "packages/shared/src/sidebarRowLayout.ts"]);
const load = (path) => import(pathToFileURL(join(upstream, path)));
const rows = await load(`${runtime}/threadRowLayout.ts`);
const list = await load(`${runtime}/threadPullRequests.ts`);

let seed = 11;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const one = (values) => values[Math.floor(random() * values.length)];
const lines = ["top", "middle", "bottom", "hidden"];
const values = ["title", "title:wrap", "projectIcon", "projectName", "environment:compact", "branch",
  "terminals", "pullRequest", "issues", "agents", "subagents", "time", "spacer", "spacer",
  "nonsense", "branch:odd"];
const stored = () => {
  if (random() < 0.05) return {};
  const made = {};
  for (const line of lines) {
    if (random() < 0.15) continue;
    made[line] = Array.from({ length: Math.floor(random() * 5) }, () => one(values));
  }
  if (random() < 0.3) made.keep = [one(["middle", "bottom", "top"])];
  return made;
};
const keys = (layout) => Object.fromEntries(["top", "middle", "bottom", "hidden"].map((line) =>
  [line, layout[line].map((t) => [t.key, t.form])]));
const whole = (layout) => ({ lines: keys(layout), keep: layout.keepLines.length > 0,
  stored: rows.storedSidebarRowLayout(layout) });

const layouts = Array.from({ length: 60 }, () => {
  const given = stored();
  const layout = rows.resolveSidebarRowLayout(given);
  const all = lines.flatMap((line) => layout[line]);
  const move = { key: one(all).key, line: one(lines), at: Math.floor(random() * 5) };
  const form = { key: one(["title", "branch", "environment", "time"]),
    form: one(["wide", "compact", "truncate", "wrap"]) };
  const keep = { kept: random() < 0.5 };
  const spacer = { line: one(["top", "middle", "bottom"]), at: Math.floor(random() * 5) };
  const absent = all.map((t) => t.key).filter(() => random() < 0.4);
  const titleLine = ["top", "middle", "bottom"].find((l) => layout[l].some((t) => t.id === "title"));
  const shown = rows.resolveSidebarRowLines({ lines: layout, titleLine, keepLines: layout.keepLines,
    hasContent: (t) => !absent.includes(t.key) });
  return {
    given, ...whole(layout), absent,
    shown: ["top", "middle", "bottom"].map((l) => shown[l] === null ? null : shown[l].map((t) => t.key)),
    move, moved: whole(rows.moveSidebarRowToken(layout, move.key, move.line, move.at)),
    form, formed: whole(rows.setSidebarRowTokenForm(layout, form.key, form.form)),
    keeping: keep, kept: whole(rows.setSidebarRowLineKept(
      rows.setSidebarRowLineKept(layout, "middle", keep.kept), "bottom", keep.kept)),
    spacer, spaced: whole(rows.insertSidebarRowSpacer(layout, spacer.line, spacer.at).layout),
  };
});

const day = () => `2026-12-${String(1 + Math.floor(random() * 6)).padStart(2, "0")}T10:00:00.000Z`;
const links = () => {
  const branches = ["main", "horn", "lamp", "tides", "buoys"];
  return Array.from({ length: 1 + Math.floor(random() * 14) }, (_, at) => {
    const number = at + 1;
    const state = one(["open", "open", "merged", "closed"]);
    return {
      host: "github.com", repository: "harbour/lighthouse", number,
      url: `https://github.com/harbour/lighthouse/pull/${number}`,
      source: one(["manual", "created", "stack-dismissed", "created"]), linkedAt: day(),
      snapshot: { state, title: `Change ${number}`, headBranch: one(branches), baseBranch: one(branches),
        isDraft: false, updatedAt: day(), syncedAt: day() },
      stack: null,
    };
  });
};
// `previewChains` of ThreadStatusIndicators.tsx, over the runtime's lines.
const preview = (all) => {
  const groups = [];
  for (const line of all) {
    const last = groups.at(-1);
    if (last !== undefined && last[0].chainKey === line.chainKey) last.push(line);
    else groups.push([line]);
  }
  const shown = [];
  let budget = 8;
  for (const group of groups) {
    if (budget <= 0) break;
    shown.push([group.length, group.slice(0, budget).map((line) => line.link.number)]);
    budget -= group.length;
  }
  return { shown, hidden: Math.max(0, all.length - 8) };
};
const previews = Array.from({ length: 30 }, () => {
  const given = links();
  return { links: given, ...preview(list.openFirstPullRequestListLines(given)) };
});

writeFileSync(new URL("expected/row-layout.json", import.meta.url),
  JSON.stringify({ layouts, previews }) + "\n");
