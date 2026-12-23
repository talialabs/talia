// Writes expected/pull_link.json: where the web app says a link into a pull request's diff points
// (`parsePullRequestAnchor`, `pullRequestLinkCommit`, `pullRequestDiffPathMatches`).
// Needs `. scripts/upstream-env.sh`, then `node pull_link.mjs`.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const require = createRequire(join(process.env.TALIA_UPSTREAM, "packages/shared/package.json"));
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/shared/src/pullRequestAnchor.ts`],
  { encoding: "utf8" },
).replace(/from "(@noble\/[^"]+)"/g, (_, name) => `from "${require.resolve(name)}"`);
const folder = mkdtempSync(join(tmpdir(), "pull-link-"));
writeFileSync(join(folder, "web.ts"), source);
const web = await import(join(folder, "web.ts"));
rmSync(folder, { recursive: true });

const path = "src/lamp.ts";
const sha = (name) => createHash(name).update(path).digest("hex");
const [long, short] = [sha("sha256"), sha("sha1")];
const commit = "a".repeat(40);
const bases = [
  "https://github.com/h/l/pull/4",
  "https://github.com/h/l/pull/4/files",
  "https://github.com/h/l/pull/4/changes",
  `https://github.com/h/l/pull/4/changes/${commit}`,
  `https://github.com/h/l/pull/4/commits/${commit}`,
  "https://github.com/h/l/pull/4/commits",
  "https://github.com/h/l/pull/4/checks",
  "https://forge.example/h/l/pulls/4/files",
  "https://bitbucket.org/h/l/pull-requests/4/diff",
  "https://gitlab.com/h/l/-/merge_requests/4",
  "https://gitlab.com/h/l/-/merge_requests/4/diffs",
  `https://gitlab.com/h/l/-/merge_requests/4/diffs?commit_id=${commit}`,
  `https://gitlab.com/h/l/-/merge_requests/4/diffs?file=${short}`,
  "https://dev.azure.com/o/p/_git/r/pullrequest/4?_a=files",
  "https://github.com/h/l",
];
const hashes = [
  "",
  `diff-${long}`,
  `diff-${long}R10`,
  `diff-${long}L3-R9`,
  `diff-${long.toUpperCase()}r2-r5`,
  `diff-${long}R0`,
  "diff-a",
  `diff-${short.slice(0, 9)}R2`,
  short,
  `${short}_3_5`,
  `${short}_7_0`,
  `diff-content-${short}_2_2`,
  `line_${short.slice(0, 9)}_12`,
  `line_${short.slice(0, 9)}_A12`,
  "issuecomment-12",
  "readme",
];
const side = (name, line) => [name, line];
const cases = bases.flatMap((base) =>
  hashes.map((hash) => {
    const url = hash ? `${base}#${hash}` : base;
    const found = web.parsePullRequestAnchor(url);
    let said = null;
    if (found?.kind === "code") said = "code";
    if (found?.kind === "diff") {
      const range = found.range && [
        side(found.range.side, found.range.start),
        side(found.range.endSide, found.range.end),
        found.range.oldLine ?? null,
      ];
      said = [found.digest, range, web.pullRequestDiffPathMatches(found.digest, path)];
    }
    return [url, said, web.pullRequestLinkCommit(url)];
  }),
);
const here = new URL("expected/pull_link.json", import.meta.url);
writeFileSync(here, `${JSON.stringify(cases)}\n`);
console.log(cases.length);
