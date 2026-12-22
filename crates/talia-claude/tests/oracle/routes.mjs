// Records what upstream makes of the model ids a cloud backend's CLI lists,
// into tests/fixtures/routes.json: the ids turns are then sent with, and in
// which folders and under which settings it sends them.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const catalogs = await load("apps/server/src/provider/ClaudeModelCatalog.ts");
const { compileClaudeModelSelection } = await load("apps/server/src/claudeModelOptions.ts");
const { makeClaudeCodeModelRoutes, resolveClaudeModelSettingsKey } = await load(
  "apps/server/src/provider/ClaudeCodeModelRoutes.ts",
);
const bundled = catalogs.BUNDLED_CLAUDE_MODEL_CATALOG;

const row = (value, resolvedModel) => ({ value, ...(resolvedModel ? { resolvedModel } : {}) });
// What the CLI's `initialize` lists on each backend: family rows that point at
// an id of the backend, and rows that are one.
const lists = {
  bedrock: [
    row("default", "us.anthropic.claude-opus-5-5-v1:0"),
    row("opus", "us.anthropic.claude-opus-5-5-v1:0"),
    row("sonnet[1m]", "us.anthropic.claude-sonnet-4-6[1m]"),
    row("haiku", "us.anthropic.claude-haiku-4-5-20251001-v1:0"),
    row("us.anthropic.claude-opus-4-6-v1"),
    row("eu.anthropic.claude-opus-4-8-v1:0"),
    row("global.anthropic.claude-sonnet-5-5-v1:0"),
    row("anthropic.claude-fable-5-2"),
  ],
  bedrockInferenceProfile: [
    row("opus", "arn:aws:bedrock:us-east-1:000000000000:inference-profile/us.anthropic.claude-opus-5-5-v1:0"),
  ],
  vertex: [
    row("default", "claude-sonnet-5-5@20261001"),
    row("opus", "claude-opus-5-5@20261001"),
    row("sonnet", "claude-sonnet-4-6@20250929"),
    row("claude-opus-4-6@20251101[1m]"),
    row("claude-haiku-4-5@20251001"),
  ],
  twice: [
    row("us.anthropic.claude-opus-5-5-v1:0"),
    row("opus", "eu.anthropic.claude-opus-5-5-v1:0"),
  ],
  unknownModel: [row("opus", "us.anthropic.claude-opus-9-v1:0"), row("claude-next@1")],
  firstParty: [
    row("default", "claude-opus-5-5"),
    row("opus", "claude-opus-5-5"),
    row("claude-haiku-4-5-20251001"),
    row("sonnet"),
  ],
  none: [],
};

const slugs = bundled.models.map((entry) => entry.model.slug);
const selections = [
  ...slugs.map((model) => ({ model })),
  ...["claude-opus-4-6", "claude-sonnet-4-6"].map((model) => ({
    model,
    options: [{ id: "contextWindow", value: "1m" }],
  })),
  { model: "opus" },
  { model: "claude-opus-4-6-20251117" },
  { model: "claude-unlisted" },
];
const compiled = (catalog) =>
  selections.map((selection) => {
    const one = compileClaudeModelSelection({ instanceId: "claudeAgent", ...selection }, catalog);
    return { apiModelId: one.apiModelId, pinnedAlias: one.pinnedAlias ?? null };
  });

const routed = Object.fromEntries(
  Object.entries(lists).map(([name, list]) => [
    name,
    compiled(catalogs.withClaudeCodeModelRoutes(bundled, list)),
  ]),
);

// ---- in which folders ----

const bedrock = { CLAUDE_CODE_USE_BEDROCK: "1", AWS_REGION: "us-east-1" };
const vertex = { CLAUDE_CODE_USE_VERTEX: "1", CLOUD_ML_REGION: "global" };
const user = { env: bedrock };
const none = {};
const cases = [
  { name: "plain", user, files: none },
  { name: "vertex", user: { env: vertex }, files: none },
  { name: "noUserSettings", files: none },
  { name: "unrelatedEnv", user, files: { "repo/.claude/settings.json": { env: { EDITOR: "vi" } } } },
  { name: "unrelatedKeys", user, files: { "repo/.claude/settings.json": { model: "opus" } } },
  {
    name: "projectNamesAModel",
    user,
    files: { "repo/.claude/settings.json": { env: { ANTHROPIC_DEFAULT_OPUS_MODEL: "x" } } },
  },
  {
    name: "projectRepeatsTheUsers",
    user,
    files: { "repo/.claude/settings.json": { env: { AWS_REGION: "us-east-1" } } },
  },
  {
    name: "projectAnotherRegion",
    user,
    files: { "repo/.claude/settings.json": { env: { AWS_REGION: "eu-west-1" } } },
  },
  {
    name: "localOverridesAModel",
    user,
    files: { "repo/.claude/settings.local.json": { modelOverrides: { "claude-opus-5-5": "x" } } },
  },
  {
    name: "userOverridesAndProjectRepeats",
    user: { env: bedrock, modelOverrides: { "claude-opus-5-5": "x" } },
    files: { "repo/.claude/settings.json": { modelOverrides: { "claude-opus-5-5": "x" } } },
  },
  {
    name: "availableModels",
    user,
    files: { "repo/.claude/settings.json": { availableModels: ["opus"] } },
  },
  {
    name: "availableModelsRepeated",
    user: { env: bedrock, availableModels: ["opus", "sonnet"] },
    files: { "repo/.claude/settings.json": { availableModels: ["opus"] } },
  },
  {
    name: "emptyAvailableModels",
    user,
    files: { "repo/.claude/settings.json": { availableModels: [] } },
  },
  {
    name: "emptyEnvAndOverrides",
    user,
    files: { "repo/.claude/settings.json": { env: {}, modelOverrides: {} } },
  },
  { name: "unreadableProject", user, files: { "repo/.claude/settings.json": "{" } },
  {
    name: "launchArgumentNamesAModel",
    user,
    files: none,
    launch: { env: { ANTHROPIC_MODEL: "x" } },
  },
  { name: "launchArgumentOther", user, files: none, launch: { env: { EDITOR: "vi" } } },
  {
    name: "ownHome",
    customHome: true,
    user: { env: { ANTHROPIC_MODEL: "x" } },
    files: none,
  },
  {
    name: "worktreeOfARootThatNamesAModel",
    user,
    worktree: true,
    files: { "repo/.claude/settings.local.json": { env: { ANTHROPIC_MODEL: "x" } } },
    cwd: "tree",
  },
  {
    name: "worktreeOfARootThatNamesNone",
    user,
    worktree: true,
    files: { "repo/.claude/settings.local.json": { env: { EDITOR: "vi" } } },
    cwd: "tree",
  },
  {
    name: "insideARepository",
    user,
    files: { "repo/.claude/settings.local.json": { env: { ANTHROPIC_MODEL: "x" } } },
    cwd: "repo/deeper",
  },
];

const results = [];
for (const one of cases) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "routes-")));
  const home = path.join(root, "home");
  const write = (file, content) => {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, typeof content === "string" ? content : JSON.stringify(content));
  };
  fs.mkdirSync(path.join(root, "state"), { recursive: true });
  fs.mkdirSync(path.join(root, "repo/.git"), { recursive: true });
  fs.mkdirSync(path.join(root, "repo/deeper"), { recursive: true });
  fs.mkdirSync(home, { recursive: true });
  if (one.worktree) {
    write(path.join(root, "tree/.git"), `gitdir: ${root}/repo/.git/worktrees/tree\n`);
    write(path.join(root, "repo/.git/worktrees/tree/commondir"), "../..\n");
  }
  if (one.user) write(path.join(home, ".claude/settings.json"), one.user);
  for (const [file, content] of Object.entries(one.files)) write(path.join(root, file), content);

  process.env.HOME = home;
  // The SDK keeps the folder it found for each value of this.
  process.env.CLAUDE_CONFIG_DIR = path.join(home, ".claude");
  const sources = one.customHome ? ["project", "local"] : ["user", "project", "local"];
  const base = bundled;
  const applies = await Effect.runPromise(
    Effect.gen(function* () {
      const routes = yield* makeClaudeCodeModelRoutes(
        (cwd) => resolveClaudeModelSettingsKey(sources, cwd).pipe(Effect.provide(NodeServices.layer)),
        path.join(root, "state"),
      );
      yield* routes.record(lists.bedrock);
      yield* routes.settle;
      const catalog = yield* routes.route(base, path.join(root, one.cwd ?? "repo"), one.launch);
      return catalog !== base;
    }),
  );
  results.push({ ...one, applies });
  fs.rmSync(root, { recursive: true, force: true });
}

fs.writeFileSync(
  `${crate}tests/fixtures/routes.json`,
  `${JSON.stringify({ lists, selections, routed, cases: results }, null, 1)}\n`,
);
