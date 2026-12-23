// Writes expected/pull_ask.json: the records the web app's own code makes of a made-up pull
// request, its explanation and the remarks that are added to a chat.
// Needs `. scripts/upstream-env.sh`, then `node pull_ask.mjs`.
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

// One function cut out of a source file: from its line to the closing one.
const cut = (source, name) => {
  const start = source.search(new RegExp(`^(export )?function ${name}\\b`, "m"));
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start);
  const close = rest.match(/^\}$/m);
  return rest.slice(0, close.index + close[0].length).replace(/^export /, "") + "\n";
};
const constant = (source, name) => {
  const found = source.match(new RegExp(`^(export )?const ${name}\\b[^]*?;$`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^export /, "") + "\n";
};
const pick = (path, names) => {
  const source = read(path);
  return names.map((name) => cut(source, name)).join("\n");
};

const DIR = "apps/web/src/components/pullRequest";
const whole = read(`${DIR}/pullRequestDetail.logic.ts`);
const logic = [
  `import { graphemeCutIndex, trimCutPrefix } from "${process.env.TALIA_UPSTREAM}/packages/shared/src/String.ts";`,
  "const COMPOSER_CONTEXT_REVIEW_TEXT_MAX_CHARS = 16000;",
  // The forge of an address, as far as these need one.
  "const terminologyForUrl = (url) => ({ singular:",
  '  url.includes("/-/merge_requests/") ? "merge request" : "pull request" });',
  "const clampReviewCommentFenceLanguage = (language) => language;",
  "const parsePullRequestAnchor = (url) => {",
  "  const anchor = pullRequestUrlHash(url);",
  '  return anchor ? { kind: "timeline", anchor } : null;',
  "};",
  // Upstream's own, over the Markdown reader it renders with (`Words`).
  `import { renderToHtml } from "${process.env.TALIA_UPSTREAM}/apps/web/node_modules/@pierre/words/dist/index.js";`,
  "const decoder = new TextDecoder();",
  cut(read("apps/web/src/markdown/wordsHast.ts"), "markdownHtmlComments"),
  pick("packages/shared/src/pullRequestAnchor.ts", [
    "pullRequestUrlHash",
    "normalizePullRequestCommentAnchor",
    "pullRequestAnchorMatchesUrl",
  ]),
  pick("packages/shared/src/reviewCommentFormat.ts", ["inferReviewCommentFenceLanguage"]),
  constant(whole, "FINDING_BODY_MAX_LENGTH"),
  constant(whole, "ANSWER_INSTRUCTIONS"),
  ...[
    "trimCommentBody",
    "visibleBody",
    "readableBody",
    "bounded",
    "boundedField",
    "reviewThreadText",
    "reviewThreadLine",
    "reviewThreadContext",
    "pullRequestContextComment",
    "buildPullRequestCommentContext",
    "remarkText",
    "reviewLineComments",
    "buildAskAboutPullRequestHandoff",
    "buildExplainPullRequestHandoff",
    "buildAddSelectionToAgentHandoff",
  ].map((name) => cut(whole, name)),
  "export { buildPullRequestCommentContext, buildAskAboutPullRequestHandoff,",
  "  buildExplainPullRequestHandoff, buildAddSelectionToAgentHandoff, readableBody };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-ask-"));
writeFileSync(join(folder, "logic.ts"), logic);
let web;
try {
  web = await import(join(folder, "logic.ts"));
} finally {
  if (!process.env.KEEP) rmSync(folder, { recursive: true });
}

const bea = { login: "bea" };
const said = (id, more) => ({
  id,
  kind: "issue-comment",
  author: bea,
  body: "What if the disk is full?",
  createdAt: "2026-12-21T12:00:00.000Z",
  path: null,
  url: null,
  ...more,
});
const REVIEW = "#pullrequestreview-7";
// What a reader of each of these sees: nothing that is hidden may go to the agent, nothing that is
// seen may be lost.
const bodies = [
  "Don`t merge yet.\n\n<!-- SECRET -->\n\nIt isn`t ready",
  "    ```\n<!-- SECRET -->",
  "``` a`b\n\n<!-- SECRET -->",
  "Write <!-- in the template. Do not merge this before the migration ran.",
  "\\<!-- shown -->",
  "text\n\n    <!-- indented code -->\n\nmore",
  "- item\n\n  <!-- in a list -->\n- two",
  "> ```\n> <!-- quoted code -->\n> ```",
  "<!-- never closed\nthe rest",
  "a\n<!-- never closed, at a line\nrest",
  "| a | `<!--` |\n|---|---|\n| <!-- c --> | d |",
  "<div>\n<!-- in html -->\n</div>",
  "<pre><!-- preformatted --></pre>",
  "`a\nb <!-- in a span --> c`",
  "~~~\n<!-- fenced -->\n~~~\nafter <!-- hidden -->",
  "a <!----> b <!--> c",
  "x <!-- a <!-- b --> y --> z",
  "[link <!-- c -->](x) ![picture <!-- d -->](x)",
  '<a href="<!-- x -->">k</a>',
  "# Title <!-- h -->",
  "- [ ] <!-- task --> do it",
  "note[^1]\n\n[^1]: <!-- foot --> words",
  "~~<!-- struck -->~~ ok",
  "Größe 🙂<!-- é --> gut",
  "seen\r\n<!-- bot\r\nlines -->\r\nalso seen",
  "see <!-- two\nlines --> this",
].map((body) => ({ body, readable: web.readableBody(body) }));

const out = [];
for (const url of [
  "https://github.com/Harbour/Lighthouse/pull/44",
  "https://gitlab.example.invalid/harbour/lighthouse/-/merge_requests/44",
]) {
  const pull = {
    number: 44,
    title: "Keep the lamp's   state",
    url,
    headBranch: "work/44",
    baseBranch: "main",
    state: "open",
    isDraft: false,
  };
  const posted = said("n1", { reviewUrl: url + REVIEW, body: "Here." });
  const thread = (id, more) => ({
    id,
    path: "src/lamp.rs",
    line: 18,
    side: "right",
    comments: [posted],
    ...more,
  });
  const threads = {
    none: [],
    one: [thread("t1")],
    before: [thread("t2", { side: "left" }), thread("t3", { line: null })],
    long: [thread("t4", { comments: [said("n2", { body: "x".repeat(1200) })] })],
  };
  const review = (body) => said("r1", { kind: "review", url: url + REVIEW, body });
  const cases = [
    ["comment", said("c1"), [], false],
    ["on a file", said("c2", { path: "src/lamp.rs", body: "a\r\n<!-- bot -->\r\nb" }), [], false],
    ["within a line", said("c4", { body: "see <!-- x --> this" }), [], false],
    ["quoted, and in code", said("c5", { body: "> <!-- a -->\n> b `<!-- c -->`\n\n```\n<!-- d -->\n```\n<!-- e" }), [], false],
    ["no words", said("c3", { body: "<!-- only -->" }), [], false],
    ["review, none posted", review("Reads well."), [], false],
    ["review, none loaded", review("Reads well."), [], true],
    ["review, two posted", review("Reads well."), threads.before, false],
    ["review, more may exist", review("Reads well."), threads.one, true],
    ["review, long", review("y".repeat(17000)), threads.one, false],
  ];
  const comments = cases.map(([name, comment, reviewThreads, truncated]) => ({
    name,
    comment,
    threads: reviewThreads,
    truncated,
    record: web.buildPullRequestCommentContext(
      { number: 44, url, reviewThreads, reviewThreadsTruncated: truncated },
      { kind: "comment", comment },
    ),
  }));
  const conversations = [...threads.one, ...threads.before, ...threads.long].map((one) => ({
    thread: one,
    record: web.buildPullRequestCommentContext(
      { number: 44, url, reviewThreads: [one] },
      { kind: "thread", thread: one },
    ),
  }));
  // A request too long to go whole, with a letter of two units where it is cut.
  const asked = ` Why is this so? ${"z".repeat(980)}\u{1f600}${"z".repeat(30)} `;
  const added = web.buildAddSelectionToAgentHandoff({
    ...pull,
    request: asked,
    comment: { id: "s", sectionTitle: "PR #44 review", text: asked },
  });
  out.push({
    pull,
    selection: {
      asked,
      prompt: added.prompt,
      sectionTitle: added.reviewComments[1].sectionTitle,
    },
    comments,
    conversations,
    ask: web.buildAskAboutPullRequestHandoff(pull),
    explain: web.buildExplainPullRequestHandoff(pull),
  });
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_ask.json", import.meta.url), `${JSON.stringify(out)}\n`);
writeFileSync(
  new URL("expected/pull_ask_bodies.json", import.meta.url),
  `${JSON.stringify(bodies)}\n`,
);
console.log(out.length, out[0].comments.length, out[0].conversations.length);
