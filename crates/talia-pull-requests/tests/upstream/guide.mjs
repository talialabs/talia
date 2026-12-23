// What upstream's own code makes of invented pull requests, diffs and model
// answers for a review guide: the prompt and the schema a model is held to,
// what is told of the settled review, and the guide that is stored.

import { file, pkg, writeExpected } from "./lib.mjs";

const Schema = await pkg("effect/Schema");
const Exit = await pkg("effect/Exit");

const server = "apps/server/src/pullRequest";
const { parseReviewGuideChange, normalizeReviewGuide } = await file(`${server}/pullRequestReviewGuideNormalize.ts`);
const { reviewGuideInputFromPullRequest } = await file(`${server}/pullRequestReviewGuideInput.ts`);
const { buildReviewGuidePrompt } = await file("packages/provider-core/src/server/textGenerationPrompts.ts");
const { toJsonSchemaObject } = await file("packages/provider-core/src/server/textGenerationUtils.ts");
const { PullRequestReviewGuide } = await file("packages/contracts/src/pullRequestReviewGuide.ts");

const emoji = "\u{1F600}";
const comment = (login, body) => ({ author: login === null ? null : { login }, body });
const thread = (more) => ({ isResolved: false, isOutdated: false, path: "src/a.ts", comments: [comment("ada", "one")], ...more });

const activities = {
  nothing: { reviewThreads: [] },
  settled: {
    reviewThreads: [
      thread({}),
      thread({ isResolved: true, comments: [comment("ada", "  Why\n<!-- hidden\n-->  this \u00a0\u2028 way? "), comment("bo", "because")] }),
      thread({ isOutdated: true, path: "src/b.ts", comments: [comment(null, "x".repeat(200))] }),
      thread({ isResolved: true, isOutdated: true, comments: [comment("cy", "y".repeat(201))] }),
      thread({ isResolved: true, comments: [comment("di", `${"z".repeat(199)}${emoji}end`)] }),
      thread({ isResolved: true, comments: [] }),
    ],
    overviewThreads: [{ isResolved: true, isOutdated: false, comments: [comment("ed", "overview \u0085 remark")] }],
  },
};

const stack = (heads) =>
  heads.map(([number, title, headSha, state]) => ({ number, title, headSha, state }));

const prompts = [
  { number: 7, title: "Make it faster", description: "A cache.", baseBranch: "main", activity: "nothing" },
  { number: 8, title: "<b>T</b>", description: "  \n ", baseBranch: "release/1", activity: "settled", instructions: "  " },
  {
    number: 12,
    title: "Layer two",
    description: `${"d".repeat(7_999)}${emoji}${"e".repeat(20)}`,
    baseBranch: "layer-one",
    activity: "nothing",
    instructions: `\n Be brief. ${"i".repeat(4_100)}\n`,
    stack: stack([
      [11, "Layer one", "a".repeat(40), "merged"],
      [12, "Layer two", "b".repeat(40), "open"],
      [13, "  ", null, "open"],
      [14, null, "c".repeat(40), "closed"],
    ]),
  },
  { number: 3, title: "One layer", description: "x", baseBranch: "main", activity: "nothing", stack: stack([[3, "One", "a".repeat(40), "open"]]) },
].map(({ activity, instructions, stack: layers, description, ...detail }) => {
  const input = reviewGuideInputFromPullRequest(
    { ...detail, body: description },
    { reviewThreads: [], ...activities[activity] },
    "f".repeat(40),
  );
  const built = buildReviewGuidePrompt({ ...input, instructions, stack: layers });
  return {
    detail: { ...detail, body: description },
    activity: activities[activity],
    instructions: instructions ?? null,
    stack: layers ?? null,
    settled: input.settledReview,
    prompt: built.prompt,
    schema: JSON.stringify(toJsonSchemaObject(built.outputSchema)),
  };
});

const outputSchema = buildReviewGuidePrompt({
  number: 1,
  title: "",
  description: "",
  baseBranch: "main",
  baseCommit: "0",
  settledReview: "",
}).outputSchema;
const decode = Schema.decodeUnknownExit(outputSchema);

const patch = [
  "diff --git a/src/a.ts b/src/a.ts",
  "index 1..2 100644",
  "--- a/src/a.ts",
  "+++ b/src/a.ts",
  "@@ -3,2 +3,4 @@ function a() {",
  "--- not a header",
  "-old",
  "+++ not a header either",
  "+b",
  "+c",
  "+d",
  "@@ -20 +22,30 @@",
  "-x",
  "+y",
  "@@ -40,0 +80,2 @@",
  "+z",
  "+w",
  "diff --git a/gone.ts b/gone.ts",
  "deleted file mode 100644",
  "--- a/gone.ts",
  "+++ /dev/null",
  "@@ -1,9 +0,0 @@",
  "-g",
  "diff --git a/img.png b/img.png",
  "Binary files differ",
  "diff --git a/with space.md b/with space.md",
  "--- a/with space.md\t",
  "+++ b/with space.md\t",
  "@@ -1 +1 @@\r",
  "-a\r",
  "+b\r",
  'diff --git "a/q\\"uote.ts" "b/q\\"uote.ts"',
  '--- "a/q\\"uote.ts"',
  '+++ "b/q\\"uote.ts"',
  "@@ -5,3 +5,3 @@",
  "-q",
  "+q",
  "",
].join("\n");
const names = ["src/a.ts", "gone.ts", "img.png", "with space.md", 'q"uote.ts', ""].join("\0");

const excerpt = (path, start, end, more = {}) => ({ path, side: "new", start, end, caption: `${start}-${end}`, ...more });
const stop = (more) => ({ title: "A stop", summary: "It does.", attention: null, excerpts: [], files: [], notes: [], questions: [], ...more });

const answers = {
  whole: {
    stops: [
      stop({
        title: "  The shape \n",
        summary: "  kept as written ",
        attention: { kind: "risk", note: "  a call " },
        excerpts: [
          excerpt("src/a.ts", 4, 4),
          excerpt("src/a.ts", 2, 30, { caption: "" }),
          excerpt("src/a.ts", 90, 81),
          excerpt("not-changed.ts", 1, 2),
          excerpt("gone.ts", 1, 100, { side: "old" }),
          excerpt("with space.md", 1, 1),
        ],
        files: [
          { path: "img.png", note: "  " },
          { path: "img.png", note: "a picture" },
          { path: "img.png", note: "another" },
          { path: "src/a.ts", note: "already shown" },
          { path: "nowhere", note: "" },
        ],
        notes: [
          { path: "src/a.ts", line: 4, title: " Why ", body: " b " },
          { path: "src/a.ts", line: 500, title: "outside", body: "" },
          { path: "src/a.ts", line: 4, title: " ", body: "untitled" },
          { path: "gone.ts", line: 3, title: "gone", body: "" },
        ],
        questions: ["  Why not? ", " ", "Why so?"],
      }),
      stop({ title: "   ", excerpts: [excerpt('q"uote.ts', 5, 6)] }),
      stop({ title: "Context", attention: { kind: "product", note: " \u00a0" }, files: [{ path: "img.png", note: "second stop" }] }),
    ],
  },
  joined: {
    stops: [
      stop({
        excerpts: [
          excerpt("src/a.ts", 22, 23, { caption: "" }),
          excerpt("src/a.ts", 30, 31, { caption: "later" }),
          excerpt("src/a.ts", 40, 41),
          excerpt("src/a.ts", 24, 39, { caption: "bridge" }),
          excerpt("src/a.ts", 3, 3),
          excerpt("src/a.ts", 5, 6, { side: "old" }),
        ],
      }),
    ],
  },
  empty: { stops: [] },
  extra: { stops: [{ ...stop({}), more: 1 }], more: true },
};

const shaped = Object.entries(answers).map(([name, answer]) => {
  const decoded = decode(answer);
  const change = parseReviewGuideChange(names, patch);
  const guide = {
    headSha: "a".repeat(40),
    generatedAt: "2026-01-02T03:04:05.006Z",
    modelSelection: { instanceId: "codex", model: "gpt-6-luna", options: [{ id: "reasoningEffort", value: "high" }] },
    ...normalizeReviewGuide(decoded.value, change),
  };
  return { name, answer, stored: Schema.encodeSync(Schema.fromJsonString(PullRequestReviewGuide))(guide) };
});

const whole = stop({ excerpts: [excerpt("src/a.ts", 1, 2)], files: [{ path: "a", note: "" }], notes: [{ path: "a", line: 1, title: "t", body: "" }] });
const without = (object, key) => Object.fromEntries(Object.entries(object).filter(([name]) => name !== key));
const refused = [
  {},
  { stops: null },
  { stops: [without(whole, "attention")] },
  { stops: [without(whole, "questions")] },
  { stops: [{ ...whole, attention: { kind: "other", note: "n" } }] },
  { stops: [{ ...whole, excerpts: [{ ...whole.excerpts[0], side: "left" }] }] },
  { stops: [{ ...whole, excerpts: [{ ...whole.excerpts[0], start: 1.5 }] }] },
  { stops: [{ ...whole, excerpts: [{ ...whole.excerpts[0], start: "1" }] }] },
  { stops: [{ ...whole, excerpts: [{ ...whole.excerpts[0], end: 2 ** 53 }] }] },
  { stops: [{ ...whole, files: [{ path: "a" }] }] },
  { stops: [{ ...whole, notes: [{ path: "a", line: 1, title: "t" }] }] },
  { stops: [{ ...whole, summary: null }] },
  { stops: [{ ...whole, questions: [1] }] },
  { stops: [whole] },
  { stops: [{ ...whole, excerpts: [{ ...whole.excerpts[0], start: -4, end: 0 }] }] },
].map((answer) => ({ answer, accepted: Exit.isSuccess(decode(answer)) }));

writeExpected("guide", { prompts, names, patch, shaped, refused });
