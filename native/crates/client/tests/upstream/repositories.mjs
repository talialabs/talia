// Writes expected/repositories.json: which repositories of a project of several the web app offers
// for a new worktree, and what it says of the choice. Needs `. scripts/upstream-env.sh`, then
// `node repositories.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
// The two functions, which the rest of the file may differ around.
const FILE = "packages/client-runtime/src/state/threadRepositories.ts";
const rules = (rev) => {
  const text = execFileSync("git", ["-C", upstream, "show", `${rev}:${FILE}`]).toString();
  const from = text.indexOf("export function worktreeRepositoryChoices(");
  return text.slice(from, text.indexOf("/** What a collapsed repository section", from));
};
if (rules("HEAD") !== rules(WEB)) throw new Error("differs from the web commit");
const load = (path) => import(join(upstream, path));
// The web app writes its sentences through this.
await load("packages/shared/src/testing/i18n.ts");
const web = await load("packages/client-runtime/src/state/threadRepositories.ts");

const folder = (path, name, state = "git", hasCommits) =>
  ({ path, name, state, ...(hasCommits === undefined ? {} : { hasCommits }) });
const folders = [
  { root: "/w/several", folders: [
    folder("/w/several", "several"),
    folder("/w/several/api", "api"),
    folder("/w/several/apps/web", "web", "git", true),
    folder("/w/several/new", "new", "git", false),
    folder("/w/several/notes", "notes", "plain"),
    folder("/w/elsewhere", "elsewhere"),
    folder("/w/several-old", "several-old"),
    folder("/w/Several/cased", "cased"),
  ] },
  { root: "/w/one/", folders: [folder("/w/one//lib", "lib")] },
].map((one) => ({
  ...one,
  choices: web.worktreeRepositoryChoices({ folders: one.folders, projectRoot: one.root }),
}));

const choices = (count) =>
  Array.from({ length: count }, (_, at) => ({ repositoryPath: `/r/${at}`, name: `${at}` }));
const selections = [];
for (const count of [null, 1, 3, 8, 9]) {
  for (const chosen of [undefined, [], ["/r/0"], ["/r/2", "/r/0"], ["/r/0", "/r/1", "/r/2"], ["/gone"]]) {
    selections.push({
      count,
      chosen: chosen ?? null,
      answer: web.resolveWorktreeRepositorySelection({
        choices: count === null ? null : choices(count),
        chosen,
      }),
    });
  }
}
for (const one of selections) one.answer.strategyRepositories ??= null;

mkdirSync("expected", { recursive: true });
writeFileSync("expected/repositories.json", JSON.stringify({ folders, selections }, null, 1) + "\n");
