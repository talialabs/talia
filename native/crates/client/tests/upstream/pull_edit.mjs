// Writes expected/pull_edit.json: how the web app's own code searches labels and reviewers of a pull
// request, and who it lets rewrite its title.
// Needs `. scripts/upstream-env.sh`, then `node pull_edit.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
// A whole file without its imports.
const whole = (path) => read(path).replace(/^import[\s\S]*?from "[^"]+";\n/gm, "");
const between = (source, from, to) => {
  const start = source.indexOf(from);
  if (start < 0) throw new Error(`no ${from}`);
  return source.slice(start, source.indexOf(to, start) + to.length) + "\n";
};

const path = read("packages/shared/src/path.ts");
const folds = [
  between(path, "const LATIN_FOLDS", "\n};"),
  between(path, "const LATIN_FOLD_PATTERN", "\n"),
  between(path, "export function foldLatinDiacritics", "\n}"),
  between(path, "export function foldLatinLowercase", "\n}"),
  between(path, "export function foldSearchText", "\n}"),
  between(read("packages/shared/src/pullRequestComposerTrigger.ts"), "export function foldPullRequestCompletionSearch", "\n}"),
].join("");
const logic = [
  "const PULL_REQUEST_CHANGE_BATCH_LIMIT = 25;",
  folds,
  whole("packages/client-runtime/src/pullRequestSelection.ts"),
  whole("packages/client-runtime/src/pullRequestReviewers.ts"),
  whole("packages/client-runtime/src/pullRequestEditing.ts"),
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-edit-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

const texts = ["Fix", "ÉCOLE", "Łódź Ørsted", "straße", "ǅemal", "ﬁle", "Ångström", "é", "ΟΔΟΣ", "й ё", "日本語", "İstanbul", "Ŀa ŉ"];
const person = (id, login, name, kind = "user") => ({ login, name, id, kind, isRequested: false });
const loaded = { truncated: true, candidates: [person("1", "mira", "Mira Ødegaard"), person("2", "oskar", null), person("2", "keepers", "Lamp keepers", "team")] };
const searched = { truncated: false, candidates: [person("2", "oskar", null), person("7", "juno", "Juno Lamp")] };
const people = ["", "  ", "mir", "odeg", "lamp", "zzz"].map((query) => ({
  loaded,
  searched,
  query,
  found: web.mergeReviewerCandidates(loaded.candidates, searched.candidates, query).map((one) => `${one.kind}:${one.id}`),
}));
const labels = [
  { name: "bug", color: "d73a4a", description: "Something is broken", isApplied: true },
  { name: "Éclair", color: null, description: null, isApplied: false },
  { name: "docs", color: null, description: "Écrit", isApplied: false },
];
const found = ["", "BUG", "broken", "ecl", "ecrit", "bug something", "nothing"].map((query) => ({
  labels,
  query,
  found: web.matchingPullRequestLabels(labels, query).map((one) => one.name),
}));
const edits = [];
for (const changeRequest of [true, false, undefined])
  for (const editChangeRequest of [true, false, undefined])
    for (const viewer of ["Mira", "oskar", undefined])
      for (const actions of [["merge"], []]) {
        const detail = {
          author: { login: "mira" },
          viewer,
          capabilities: changeRequest === undefined ? {} : { edit: { changeRequest, comment: true } },
          viewerPermissions: { editChangeRequest, actions },
        };
        edits.push({ detail, can: web.canEditPullRequestChangeRequest(detail) });
      }

const out = {
  folds: texts.map((text) => ({ text, folded: web.foldPullRequestCompletionSearch(text) })),
  people,
  labels: found,
  edits,
};
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_edit.json", import.meta.url), JSON.stringify(out) + "\n");
console.log("ok", out.folds.length, people.length, found.length, edits.length);
