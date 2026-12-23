// Writes expected/pull_context.json: whether the web app takes a file's two texts for those a patch
// was made from before it opens unchanged lines (`reproducesPatch`), for made-up files.
// Needs `. scripts/upstream-env.sh`, then `node pull_context.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
const one = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};

const pierre = realpathSync(join(process.env.TALIA_UPSTREAM, "apps/web/node_modules/@pierre/diffs"));
const { parsePatchFiles } = await import(join(pierre, "dist/index.js"));

const loader = read("apps/web/src/lib/diffFileContents.ts");
const spaces = read("apps/web/src/lib/diffRendering.ts").match(
  /^export const GIT_IGNORED_WHITESPACE = .*;$/m,
)[0];
const source = [
  spaces,
  ...["splitLines", "sameLine", "hunkSideEnd", "hunkSideMatches", "reproducesPatch"].map((name) =>
    one(loader, name),
  ),
].join("\n");
const folder = mkdtempSync(join(tmpdir(), "pull-context-"));
writeFileSync(join(folder, "web.ts"), source);
const web = await import(join(folder, "web.ts"));

let seed = 11;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const word = () => ["lamp", "wick", "oil", "  oil", "horn\t", "", "fog"][random(7)];
const text = (lines, ends) => lines.join("\n") + (lines.length && ends ? "\n" : "");
const changed = (lines) => {
  const next = [...lines];
  for (let edits = 1 + random(3); edits > 0; edits -= 1) {
    const at = random(next.length + 1);
    const how = random(3);
    if (how === 0) next.splice(at, 0, word());
    else if (how === 1) next.splice(at, 1);
    else next.splice(at, 1, word());
  }
  return next;
};
const hunksOf = (patch) => {
  const hunks = [];
  for (const line of patch.split("\n")) {
    const head = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
    if (head) {
      hunks.push([+head[1], +(head[2] ?? 1), +head[3], +(head[4] ?? 1), []]);
    } else if (hunks.length && /^[ +-]/.test(line)) {
      hunks.at(-1)[4].push([line[0], line.slice(1)]);
    }
  }
  return hunks;
};

mkdirSync(join(folder, "a"));
const cases = [];
while (cases.length < 600) {
  const old = Array.from({ length: 1 + random(30) }, word);
  const now = changed(old);
  const before = text(old, random(4) > 0);
  const after = text(now, random(4) > 0);
  writeFileSync(join(folder, "a/old"), before);
  writeFileSync(join(folder, "a/new"), after);
  let patch = "";
  const flags = random(4) === 0 ? ["-w"] : [];
  try {
    execFileSync("git", ["diff", "--no-index", ...flags, "a/old", "a/new"], {
      cwd: folder,
      encoding: "utf8",
    });
  } catch (error) {
    patch = error.stdout;
  }
  const file = parsePatchFiles(patch)[0]?.files[0];
  if (!file || file.hunks.length === 0) continue;
  // The texts it was made from, and ones that have changed since.
  const pairs = [
    [before, after],
    [before, text(changed(now), true)],
    [text(changed(old), true), after],
    [before, `${after}more\n`],
  ];
  const [was, is] = pairs[random(pairs.length)];
  cases.push([hunksOf(patch), was, is, web.reproducesPatch(file, was, is)]);
}
rmSync(folder, { recursive: true });
const here = new URL("expected/pull_context.json", import.meta.url);
writeFileSync(here, `${JSON.stringify(cases)}\n`);
console.log(cases.length, cases.filter((one) => one[3]).length);
