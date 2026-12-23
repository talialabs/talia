// Writes expected/link-subject.json: which comment or commit of a pull request's talk the web app
// shows for a link. Needs `. scripts/upstream-env.sh`, then `node link_subject.mjs`.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
// The web app's text of the two files, which the checkout's own may have moved past; what they
// import is read from the checkout.
const taken = ["apps/web/src/components/pullRequest/pullRequestDetail.logic.ts",
  "packages/shared/src/pullRequestAnchor.ts"];
const web = `${upstream}/apps/web`;
const asTheWebHasThem = {
  name: "web-commit", enforce: "pre",
  load(id) {
    const file = taken.find((path) => id.split("?")[0] === `${upstream}/${path}`);
    return file && execFileSync("git", ["-C", upstream, "show", `${WEB}:${file}`], { encoding: "utf8", maxBuffer: 1 << 24 });
  },
};
const { createServer } = await import(`${web}/node_modules/vite/dist/vite/node/index.js`);
const server = await createServer({
  configFile: false, root: web, logLevel: "error", appType: "custom", plugins: [asTheWebHasThem],
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true },
  resolve: { alias: {
    "@pierre/words/core": `${web}/node_modules/@pierre/words/dist/core.js`,
    "@pierre/words/wasm": `${web}/node_modules/@pierre/words/dist/words.wasm.mjs`, "~": `${web}/src`,
  } },
});
const logic = await server.ssrLoadModule("/src/components/pullRequest/pullRequestDetail.logic.ts");

const pull = "https://github.com/harbour/lighthouse/pull/44";
const at = (minute) => `2026-03-01T10:${String(minute).padStart(2, "0")}:00.000Z`;
const oid = "0123456789abcdef0123456789abcdef01234567";
const long = "The lamp is lit too late in winter. ".repeat(12);
const bodies = {
  "issuecomment-1": "Plain words,\nover **two** lines with `code` and a [link](https://example.com/x).",
  "issuecomment-2": "# Title\n\n- one\n- [x] done\n- [ ] not\n\n```rs\nfn hidden() {}\n```\n\nafter <br> it<!-- unseen -->",
  "issuecomment-3": "> [!NOTE]\n> Read this.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n![a picture](x.png)end",
  "issuecomment-4": long,
  "issuecomment-5": "   ",
  "issuecomment-6": "<details><summary>More</summary>\n\nHidden *words*.\n\n</details>",
};
const comment = (id, url, more = {}) => ({ id, url, author: { login: "mira" }, body: bodies[id] ?? `Words of ${id}.`, createdAt: at(1), ...more });
const activity = {
  comments: [
    ...Object.keys(bodies).map((id) => comment(id, `${pull}#${id}`)),
    comment("pullrequestreview-7", `${pull}#pullrequestreview-7`, { reviewState: "CHANGES_REQUESTED" }),
    comment("pullrequestreview-8", `${pull}#pullrequestreview-8`, { reviewState: "COMMENTED", author: null }),
  ],
  reviewThreads: [{ comments: [
    comment("later", `${pull}#discussion_r12`, { createdAt: at(9), reviewUrl: `${pull}#pullrequestreview-9` }),
    comment("first", `${pull}#discussion_r11`, { createdAt: at(2), reviewUrl: `${pull}#pullrequestreview-9`, reviewState: "approved" }),
    comment("note", "https://gitlab.com/harbour/chart/-/merge_requests/3#note_5"),
  ] }],
  overviewThreads: [],
  commits: [{ oid, messageHeadline: "Light the lamp at dusk", committedDate: at(3), authors: [{ login: "oskar" }] }],
};

const merge = "https://gitlab.com/harbour/chart/-/merge_requests/3";
const urls = [
  pull, `${pull}/files`, `${pull}#`, `${pull}#summary`,
  ...[1, 2, 3, 4, 5, 6].map((n) => `${pull}#issuecomment-${n}`),
  `${pull}#issuecomment-99`, `${pull}#ISSUECOMMENT-1`, `${pull}#issuecomment%2D1`, `${pull}#issuecomment-%zz`,
  `${pull}#pullrequestreview-7`, `${pull}#pullrequestreview-8`, `${pull}#pullrequestreview-9`, `${pull}#pullrequestreview-10`,
  `${pull}#discussion_r11`, `${pull}#r12`, `${pull}/files#r11`, `${pull}/files#discussion-diff-12R3`,
  `${pull}#discussion-diff-11L3-R5`, `${pull}#discussion-diff-11x`, `${pull}#event-4`, `${pull}#diff-abcdef123`,
  `${merge}#note_5`, `${merge}/diffs#note_5`, `https://github.com/a/b/pull/1#note_5`,
  `${pull}/commits/${oid}`, `${pull}/commits/${oid.toUpperCase()}/`, `${pull}/changes/${oid}`,
  `${pull}/commits/0123456`, `${pull}/commits/${"f".repeat(40)}`, `${merge}/diffs?commit_id=${oid}`,
  `${merge}?commit_id=${oid}`, `https://bitbucket.org/a/b/pull-requests/2/commits/${oid}`,
];
const cases = urls.map((url) => {
  const found = logic.pullRequestLinkSubject(url, activity);
  return { url, subject: found === null ? null
    : found.kind === "commit" ? { kind: "commit", oid: found.commit.oid.slice(0, 7), headline: found.commit.messageHeadline }
    : { kind: "comment", author: found.author?.login ?? "ghost", createdAt: found.createdAt,
        outcome: logic.pullRequestReviewOutcome(found.reviewState), excerpt: found.excerpt } };
});
await server.close();
writeFileSync(join(import.meta.dirname, "expected", "link-subject.json"), `${JSON.stringify({ activity, cases })}\n`);
console.log(cases.length, cases.filter((c) => c.subject).length);
