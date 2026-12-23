// Writes expected/pull_empty.json: the sentences the web app says under an empty list of pull
// requests, and the search as its title cuts it.
// Needs `. scripts/upstream-env.sh`, then `node pull_empty.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });

const filtersSource = read("apps/web/src/components/pullRequest/PullRequestListFilters.tsx");
const emptySource = read("apps/web/src/components/pullRequest/PullRequestListEmptyState.tsx");
const cut = (source, from, to) => {
  const start = source.indexOf(from);
  const end = source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`no ${from}`);
  return source.slice(start, end + to.length);
};

// The messages are English and stand in the source, so the translator only fills them in.
const stand = `
const msg = (parts: any, ...held: any[]) =>
  typeof parts === "string"
    ? parts
    : parts.reduce((said: string, part: string, index: number) => {
        const value = held[index - 1];
        const filled = typeof value === "object" ? Object.values(value)[0] : value;
        return said + filled + part;
      });
const part = msg;
const gtSelect = (input: any, options: any) => options[Object.values(input)[0] as string] ?? options.other;
const plural = (input: any, options: any) => (input.count === 1 ? options.one : options.other);
`;
const whole = cut(
  filtersSource,
  "export function describePullRequestListFilters",
  'clauses.join(" ");\n}\n',
);
const clauses = cut(filtersSource, "const REVIEW_CLAUSES", ">;\n");
const short = cut(emptySource, "const queryGraphemes", "\n}\n");

const host = mkdtempSync(join(realpathSync(tmpdir()), "pull-empty-"));
const module = async (name, source) => {
  const file = join(host, name);
  writeFileSync(file, source);
  return import(pathToFileURL(file).href);
};
const { describePullRequestListFilters } = await module(
  "filters.ts",
  `${stand}\nconst m = (said: string) => said;\n${clauses}\n${whole}`,
);
const { shortQuery } = await module("short.ts", `${short}\nexport { shortQuery };\n`);

const inputs = [];
const add = (input) =>
  inputs.push({ state: "open", involvement: "all", filters: {}, ...input });
add({});
for (const state of ["all", "closed", "merged"]) add({ state });
for (const involvement of ["authored", "reviewing"]) add({ involvement });
add({ filters: { author: "mara" } });
add({ filters: { labels: [["bug"]] } });
add({ filters: { labels: [["bug", "p1"], ["ui"]] } });
for (const draft of ["only", "hide"]) add({ filters: { draft } });
for (const review of ["approved", "changes-requested", "review-required", "none"])
  add({ filters: { review } });
for (const checks of ["passing", "failing"]) add({ filters: { checks } });
add({ hostLabel: "GitHub" });
add({ projectLabel: "lighthouse" });
add({
  state: "merged",
  involvement: "authored",
  filters: { author: "me", labels: [["bug"]], draft: "hide", review: "none", checks: "failing" },
  hostLabel: "git.example.com",
  projectLabel: "harbour map",
});

const queries = [
  "lamp",
  "a".repeat(48),
  "a".repeat(49),
  `${"word ".repeat(9)}tail that goes on`,
  `${"é".repeat(50)}`,
  `${"a".repeat(47)}🙂 and more`,
];
const out = {
  summaries: inputs.map((input) => ({ input, said: describePullRequestListFilters(input) })),
  queries: queries.map((query) => ({ query, shown: shortQuery(query) })),
};
rmSync(host, { recursive: true });
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_empty.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
