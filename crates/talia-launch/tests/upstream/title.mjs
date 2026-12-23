// Records what upstream's title generation makes of the same inputs: the prompt
// of `buildThreadTitlePrompt`, the context of a conversation, the cleaning of a
// title, and `ClaudeTextGeneration` run against `fake-claude.sh`. Run by
// regenerate.sh, on stdin, in upstream's apps/server.
//
//   node --input-type=module - <out.json> <fake-claude.sh> < title.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { ClaudeSettings } from "@t3tools/contracts";
import { buildBranchNamePrompt, buildThreadTitlePrompt } from "@t3tools/provider-core/server/textGenerationPrompts";
import { formatThreadTitleContext } from "@t3tools/provider-core/server/threadTitleContext";
import { generatedThreadTitle } from "@t3tools/provider-core/server/textGenerationOperations";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";

import * as ServerConfig from "./src/config.ts";
import { makeClaudeTextGeneration } from "./src/textGeneration/ClaudeTextGeneration.ts";

const [out, fake] = process.argv.slice(2);

const long = (word, count) => Array.from({ length: count }, (_, i) => `${word}${i}`).join(" ");
const file = (name, mimeType, sizeBytes, id = `thread-a-${name}`) => ({
  type: mimeType.startsWith("image/") ? "image" : "file",
  id,
  name,
  mimeType,
  sizeBytes,
});

// Prompts.
const prompts = [
  { message: "Fix the login button" },
  { message: "Fix the login button", projectTitle: ' My "shop" ' },
  { message: "Fix it", instructions: "  In German.  " },
  { message: "Fix it", instructions: "   " },
  { message: "look", attachments: [file("a.png", "image/png", 12), file("b.txt", "text/plain", 9)] },
  { message: long("word", 2000) },
  { message: "😀".repeat(5000) },
  { message: "USER:\nhello", previousTitle: "Old \"title\"", projectTitle: "shop" },
  { message: "[Earlier content truncated]\n\n" + long("w", 3000), previousTitle: "Old" },
  {
    message: "Now the other way",
    forkSource: { title: "Source", history: long("history", 1500) },
    projectTitle: "shop",
  },
  { message: "Again", previousTitle: "T", forkSource: { title: "S", history: "USER:\nx" } },
  { message: "x", linkedContext: "https://e.com\n{}" },
].map((input) => ({ input, prompt: buildThreadTitlePrompt(input).prompt }));

// Prompts for a branch name.
const modes = ["semantic", "static", "custom"];
const branchPrompts = [
  ...modes.map((mode) => ({ naming: { mode, prefix: "me", instructions: " Start with JIRA-1. " }, message: "Fix the login button" })),
  { naming: { mode: "custom", prefix: "", instructions: "  " }, message: "Fix it" },
  { naming: { mode: "custom", prefix: "", instructions: long("rule", 4000) }, message: long("word", 2000) },
  {
    naming: { mode: "semantic", prefix: "", instructions: "" },
    message: "look",
    attachments: [file("a.png", "image/png", 12), { ...file("b.txt", "text/plain", 9), fullSizeBytes: 99 }],
  },
].map((input) => ({ input, prompt: buildBranchNamePrompt(input).prompt }));

// Conversations.
const user = (text, more = {}) => ({ role: "user", text, ...more });
const assistant = (text, more = {}) => ({ role: "assistant", text, ...more });
const citation = (more = {}, href) => {
  const query = new URLSearchParams({
    text: "the cited words",
    start: "3",
    end: "18",
    prefix: "a ",
    suffix: " b",
    ...more,
  });
  return `[Assistant quote](${href ?? `t3-citation://v1/env/thread%3A1/message%201?${query}`})`;
};
const conversations = [
  [],
  [user("hello"), assistant("hi")],
  [user("   "), { role: "system", text: "s" }, { role: "reasoning", text: "r" }, assistant("")],
  [user("/compact"), user("note", { createdBy: "agent", creationSource: "server" }), user("kept")],
  [
    user(
      "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]",
      { attachments: [file("shot.png", "image/png", 3)] },
    ),
    user(
      "Ultrathink:\n[User attached one or more files without additional text. Respond using the conversation context and the attached files.]",
    ),
  ],
  [user("say", { attachments: [file("Voice.wav", "audio/wav", 1044), file("Voice 2.wav", "audio/wav", 45), file("recording-1234567890123-900ms.m4a", "audio/mp4", 9)] })],
  [user(`see ${citation()} and ${citation({ comment: "why?" })}`)],
  [user(citation({ start: "9", end: "9" })), user(citation({ extra: "1" })), user(citation({ text: "  " })), user(citation({}, "t3-citation://v1/a/b?text=x&start=0&end=1&prefix=&suffix="))],
  [
    user(long("first", 600), { attachments: [file("one.png", "image/png", 1)] }),
    assistant(long("answer", 900)),
    ...Array.from({ length: 6 }, (_, i) =>
      user(long(`later${i}-`, 200), { attachments: [file(`${i}.png`, "image/png", 1)] }),
    ),
    assistant(long("last", 700)),
  ],
  [user("start"), ...Array.from({ length: 80 }, (_, i) => user(long(`n${i}-`, 40)))],
  [user("😀".repeat(3000)), assistant("é".repeat(9000))],
].map((messages) => ({ messages, context: formatThreadTitleContext(messages) }));

// Titles.
const raws = [
  "  Fix the login  ",
  '"Quoted title"',
  "'a' and 'b'",
  "`code`",
  '{"title":"Wrapped","needsRefinement":false}',
  '{"title":7}',
  "first line\nsecond",
  "a \t  b",
  "",
  "   \n  ",
  '""',
  "Title",
  " TITLE ",
  "x".repeat(130),
  "👨‍👩‍👧".repeat(30),
  "word ".repeat(40),
];
const titles = await Promise.all(
  raws.map(async (raw) => ({
    raw,
    result: await Effect.runPromise(
      generatedThreadTitle(raw).pipe(
        Effect.map((title) => ({ title })),
        Effect.catch((error) => Effect.succeed({ error: error.detail })),
      ),
    ),
  })),
);

// The command line.
const png = Buffer.from("89504e470d0a1a0a0000000d49484452", "hex");
const ok = (structured) => ({ stdout: JSON.stringify({ type: "result", structured_output: structured }) });
const title = ok({ title: "Login button", needsRefinement: false });
const haiku = { model: "claude-haiku-5-5" };
const runs = [
  { name: "default", selection: haiku, plan: [title] },
  { name: "alias", selection: { model: "opus" }, plan: [title] },
  {
    name: "options",
    selection: {
      model: "claude-opus-5-5",
      options: [
        { id: "effort", value: "max" },
        { id: "thinking", value: false },
        { id: "fastMode", value: true },
        { id: "ultracode", value: true },
      ],
    },
    plan: [title],
  },
  {
    name: "own-model",
    selection: { model: "my-model", options: [{ id: "effort", value: "high" }] },
    config: { customModels: ["my-model"] },
    plan: [title],
  },
  {
    name: "settings",
    selection: haiku,
    config: { homePath: "claude-home", launchArgs: `--settings '{"env":{"A":"1"},"disableAllHooks":false}'` },
    plan: [title],
  },
  { name: "bad-settings", selection: haiku, config: { launchArgs: "--settings '{oops'" }, plan: [] },
  { name: "array", selection: haiku, plan: [{ stdout: JSON.stringify([{ type: "system" }, { type: "result", structured_output: { title: "From the list" } }]) }] },
  { name: "old-cli", selection: haiku, plan: [{ stderr: "error: unknown option '--no-session-persistence'\n", code: 1 }, title] },
  { name: "stderr", selection: haiku, plan: [{ stderr: "  Not logged in\n", code: 1 }] },
  { name: "error-result", selection: haiku, plan: [{ stdout: JSON.stringify({ type: "result", is_error: true, result: "API Error: 401 unauthorized" }), stderr: "noise", code: 1 }] },
  { name: "errors-list", selection: haiku, plan: [{ stdout: JSON.stringify([{ type: "result", is_error: true, errors: ["[ede_diagnostic] x", "one", "two"] }]), code: 1 }] },
  { name: "silent", selection: haiku, plan: [{ code: 3 }] },
  { name: "not-json", selection: haiku, plan: [{ stdout: "hello" }] },
  { name: "no-structured", selection: haiku, plan: [{ stdout: "{}" }] },
  { name: "wrong-shape", selection: haiku, plan: [ok({ name: "x" })] },
  { name: "placeholder", selection: haiku, plan: [ok({ title: "Title" })] },
  { name: "image", selection: haiku, images: true, plan: [{ stdout: `{"type":"system"}\n${title.stdout}\n` }] },
  { name: "image-refused", selection: haiku, images: true, plan: [{ stdout: "This model does not support image input", code: 1 }, title] },
  { name: "regenerate", selection: haiku, previousTitle: "Old", instructions: "Short.", projectTitle: "shop", plan: [title] },
  ...modes.map((mode) => ({
    name: `branch-${mode}`,
    selection: haiku,
    naming: { mode, prefix: "me/you", instructions: "Short." },
    plan: [ok({ branch: " Fix/The Login " })],
  })),
  { name: "branch-image", selection: haiku, images: true, naming: { mode: "semantic", prefix: "", instructions: "" }, plan: [{ stdout: JSON.stringify({ type: "result", structured_output: { branch: "fix/login" } }) }] },
  { name: "branch-wrong-shape", selection: haiku, naming: { mode: "semantic", prefix: "", instructions: "" }, plan: [title] },
];

const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "title-")));
const decodeSettings = Schema.decodeSync(ClaudeSettings);
const layer = ServerConfig.ServerConfig.layerTest(root, { prefix: "title-base-" }).pipe(
  Layer.provideMerge(NodeServices.layer),
);

const recorded = await Effect.runPromise(
  Effect.gen(function* () {
    const config = yield* ServerConfig.ServerConfig;
    const results = [];
    for (const run of runs) {
      const folder = NodePath.join(root, run.name);
      const log = NodePath.join(folder, "log");
      const plan = NodePath.join(folder, "plan");
      NodeFS.mkdirSync(log, { recursive: true });
      NodeFS.mkdirSync(plan);
      run.plan.forEach((step, n) => {
        if (step.stdout !== undefined) NodeFS.writeFileSync(`${plan}/${n}.stdout`, step.stdout);
        if (step.stderr !== undefined) NodeFS.writeFileSync(`${plan}/${n}.stderr`, step.stderr);
        if (step.code !== undefined) NodeFS.writeFileSync(`${plan}/${n}.code`, String(step.code));
      });
      const settings = { ...run.config };
      if (settings.homePath) settings.homePath = NodePath.join(root, settings.homePath);
      const attachments = run.images
        ? [file("shot.png", "image/png", png.length, "thread-a-00000000-0000-4000-8000-000000000001")]
        : [];
      if (run.images) {
        NodeFS.mkdirSync(config.attachmentsDir, { recursive: true });
        NodeFS.writeFileSync(NodePath.join(config.attachmentsDir, `${attachments[0].id}.png`), png);
      }
      const generation = yield* makeClaudeTextGeneration(
        decodeSettings({ ...settings, binaryPath: fake }),
        { PATH: process.env.PATH, HOME: process.env.HOME, FAKE_LOG: log, FAKE_PLAN: plan },
      );
      const input = {
        cwd: root,
        message: "Fix the login button",
        modelSelection: { instanceId: "claudeAgent", ...run.selection },
        attachments,
        ...(run.previousTitle ? { previousTitle: run.previousTitle } : {}),
        ...(run.instructions ? { instructions: run.instructions } : {}),
        ...(run.projectTitle ? { projectTitle: run.projectTitle } : {}),
      };
      const generate = run.naming
        ? generation.generateBranchName({ ...input, naming: run.naming, responseTimeout: "20 seconds" })
        : generation.generateThreadTitle(input);
      const result = yield* generate.pipe(
        Effect.map((generated) => ({ title: generated.title ?? generated.branch })),
        Effect.catch((error) => Effect.succeed({ error: error.detail })),
      );
      const starts = NodeFS.readdirSync(log)
        .sort((a, b) => a - b)
        .map((n) => {
          const read = (name) => NodeFS.readFileSync(NodePath.join(log, n, name), "utf8");
          return {
            argv: read("argv").split("\0").slice(0, -1),
            stdin: read("stdin"),
            cwd: read("cwd").trim().replace(NodeFS.realpathSync(config.baseDir), "$BASE").replace(root, "$ROOT"),
            configDir: read("config-dir").replace(root, "$ROOT"),
          };
        });
      results.push({ ...run, attachments, starts, result });
    }
    return results;
  }).pipe(Effect.provide(layer), Effect.scoped),
);

// An investigation, as a review guide asks for one: what the CLI may do, and
// what of the user's settings goes along.
const userSettings = (from) => ({
  env: { FROM: from, TOKEN: "made-up" },
  hooks: { Stop: [] },
  permissions: {
    allow: ["Bash(rm:*)"],
    ask: ["Read"],
    deny: ["Read(./secret)", "Bash(curl:*)"],
    defaultMode: "bypassPermissions",
    additionalDirectories: ["/"],
  },
});
const launched = JSON.stringify({
  env: { B: "2" },
  disableAllHooks: false,
  permissions: { allow: ["Bash(sh:*)"], deny: ["Bash(curl:*)", "Write"], defaultMode: "acceptEdits" },
});
const investigations = [
  {
    name: "settings",
    files: {
      "claude-home/settings.json": userSettings("home"),
      "claude-home/.claude/settings.json": userSettings("dot-claude"),
    },
    config: { homePath: "claude-home", launchArgs: `--settings '${launched}'` },
    plan: [ok({ stops: [] })],
  },
  {
    name: "allow-only",
    files: { "claude-home/settings.json": { permissions: { allow: ["Bash(rm:*)"] } } },
    config: { homePath: "claude-home" },
    plan: [ok({ stops: [] })],
  },
  { name: "bare", config: {}, plan: [ok({ stops: [] })] },
  { name: "fails", config: {}, plan: [{ stderr: "Not logged in\n", code: 1 }] },
];
const investigated = await Effect.runPromise(
  Effect.gen(function* () {
    const results = [];
    for (const run of investigations) {
      const folder = NodePath.join(root, "investigate", run.name);
      const log = NodePath.join(folder, "log");
      const plan = NodePath.join(folder, "plan");
      const checkout = NodePath.join(folder, "checkout");
      const project = NodePath.join(folder, "project");
      for (const made of [log, plan, checkout, project]) NodeFS.mkdirSync(made, { recursive: true });
      for (const [path, content] of Object.entries(run.files ?? {})) {
        const at = NodePath.join(folder, path);
        NodeFS.mkdirSync(NodePath.dirname(at), { recursive: true });
        NodeFS.writeFileSync(at, JSON.stringify(content));
      }
      run.plan.forEach((step, n) => {
        for (const part of ["stdout", "stderr", "code"]) {
          if (step[part] !== undefined) NodeFS.writeFileSync(`${plan}/${n}.${part}`, String(step[part]));
        }
      });
      const settings = { ...run.config };
      if (settings.homePath) settings.homePath = NodePath.join(folder, settings.homePath);
      const generation = yield* makeClaudeTextGeneration(
        decodeSettings({ ...settings, binaryPath: fake }),
        { PATH: process.env.PATH, HOME: process.env.HOME, FAKE_LOG: log, FAKE_PLAN: plan },
      );
      const result = yield* generation
        .generateReviewGuide({
          cwd: checkout,
          projectCwd: project,
          projectId: "p",
          number: 7,
          title: "A change",
          description: "",
          baseBranch: "main",
          baseCommit: "0".repeat(40),
          settledReview: "",
          stack: [],
          modelSelection: { instanceId: "claudeAgent", ...haiku },
        })
        .pipe(
          Effect.map((generated) => ({ guide: generated })),
          Effect.catch((error) => Effect.succeed({ error: error.detail })),
        );
      const starts = NodeFS.readdirSync(log)
        .sort((a, b) => a - b)
        .map((n) => {
          const read = (name) => NodeFS.readFileSync(NodePath.join(log, n, name), "utf8");
          const argv = read("argv").split("\0").slice(0, -1);
          const at = argv.indexOf("--settings") + 1;
          if (NodeFS.existsSync(argv[at])) throw new Error("upstream left the settings file");
          argv[at] = "$SETTINGS";
          return { argv, settings: JSON.parse(read("settings")) };
        });
      results.push({ ...run, starts, result });
    }
    return results;
  }).pipe(Effect.provide(layer), Effect.scoped),
);

NodeFS.rmSync(root, { recursive: true, force: true });
NodeFS.writeFileSync(
  out,
  `${JSON.stringify({ prompts, branchPrompts, conversations, titles, runs: recorded, investigations: investigated }, null, 1)}\n`,
);
