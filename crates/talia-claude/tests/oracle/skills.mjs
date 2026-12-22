// Records which skills upstream finds in made-up homes and what it makes of
// messages that name them, into tests/fixtures/skills.json. `<dir>` stands for
// the case's folder: `<dir>/home`, `<dir>/work` and, for `/etc/claude-code`,
// `<dir>/managed`.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const { discoverClaudeSkills } = await load("apps/server/src/provider/Drivers/ClaudeSkills.ts");
const { hasClaudeSkillMention, planClaudeSkillDispatch } = await load(
  "apps/server/src/provider/Drivers/ClaudeSkillDispatch.ts",
);
const HostProcess = await bare("@t3tools/shared/HostProcess");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const Effect = await bare("effect/Effect");
const FileSystem = await bare("effect/FileSystem");

const org = "11111111-2222-3333-4444-555555555555";
const account = "AAAAAAAA-bbbb-cccc-dddd-eeeeeeeeeeee";
const bucket = `${org}_${account.toLowerCase()}`;
const skill = (fields = "description: It helps") => `---\n${fields}\n---\nDo it.\n`;
const plugin = (value) => JSON.stringify(value);
const user = "home/.claude";
const settings = (value) => ({ [`${user}/settings.json`]: JSON.stringify(value) });
const installed = (plugins) => ({
  [`${user}/plugins/installed_plugins.json`]: JSON.stringify({ version: 2, plugins }),
});
const cached = (name) => `<dir>/home/.claude/plugins/cache/${name}`;
const manifest = ".claude-plugin/plugin.json";

/** One skill for each text, as the whole `SKILL.md`. */
const texts = {
  plain: "No frontmatter.\n",
  empty: "",
  "empty-block": "---\n\n---\n",
  "no-end": "---\nname: x\n",
  crlf: "---\r\ndescription: With returns\r\nname: other\r\n---\r\nText",
  "ends-with-the-file": "---\ndescription: No text\n---",
  bom: "\ufeff---\ndescription: After a mark\n---\n",
  "later-block": "\n---\ndescription: Not at the top\n---\n",
  "two-blocks": "---\ndescription: One\n---\n---\ndescription: Two\n---\n",
  longer: "---\ndescription: One\n----\nx: 1\n---\n",
  colon: skill("description: Use when: the user asks"),
  "colon-comment": skill("description: Use when: asked # not this"),
  "colon-quoted": skill('description: "Use when: asked"'),
  "colon-half-quoted": skill('description: "Use" when: asked'),
  special: skill("description: Use [this] {or that}: now"),
  star: skill("description: *.rs files"),
  "star-colon": skill("description: *.rs files: all"),
  percent: skill("description: %d of them"),
  at: skill("description: @someone's skill"),
  tick: skill("description: `code` first"),
  bang: skill("description: ! first"),
  tag: skill("description: !tag first"),
  flow: skill("description: [a, b]"),
  "flow-open": skill("description: [a, b"),
  "flow-map": skill("description: {a: b}"),
  number: skill("description: 12"),
  boolean: skill("description: true"),
  nothing: skill("description:"),
  spaces: skill('description: "  spaced  "'),
  folded: skill("description: >-\n  One\n  line\n\n  and more"),
  literal: skill("description: |\n  One\n  line"),
  several: skill("description: One\n  goes on"),
  "several-broken": skill("description: One: two\n  goes on: here"),
  hash: skill("description: C# and F#"),
  unicode: skill("description: Größe – 数 😀"),
  escapes: skill('description: "Tab\\tand \\u00e9"'),
  list: "---\n- a\n- b\n---\n",
  text: "---\njust text\n---\n",
  tabs: "---\ndescription:\tTabbed\nother:\n\t- x\n---\n",
  twice: skill("description: One\ndescription: Two"),
  extra: skill("description: One\nallowed-tools: Bash(git:*), Read\nmetadata:\n  a: 1"),
  comment: skill("# first\ndescription: One # last"),
  dates: skill("description: 2024-01-01"),
  "single-quoted": skill("description: 'It''s here'"),
  ...Object.fromEntries(
    ["true", "false", "yes", "no", "Yes", "ON", "off", "y", "n", "1", "0", "1.0", "2", '"true"', "' no '", "null", "~", "True", "FALSE", "[]"].flatMap(
      (value, at) => [
        [`model-${at}`, skill(`disable-model-invocation: ${value}`)],
        [`user-${at}`, skill(`user-invocable: ${value}`)],
      ],
    ),
  ),
};

const scan = [
  { name: "nothing", cwd: null },
  {
    name: "texts",
    files: Object.fromEntries(
      Object.entries(texts).map(([name, text]) => [`work/.claude/skills/${name}/SKILL.md`, text]),
    ),
  },
  {
    name: "the first of a name wins",
    files: {
      "managed/.claude/skills/one/SKILL.md": skill("description: machine"),
      [`${user}/skills/one/SKILL.md`]: skill("description: user"),
      [`${user}/skills/two/SKILL.md`]: skill("description: user"),
      "work/.claude/skills/one/SKILL.md": skill("description: project"),
      "work/.claude/skills/two/SKILL.md": skill("description: project"),
      "work/.claude/skills/three/SKILL.md": skill("description: project"),
      "more/.claude/skills/three/SKILL.md": skill("description: added"),
      "more/.claude/skills/four/SKILL.md": skill("description: added"),
    },
    launchArgs: "--add-dir ../more --add-dir nowhere",
  },
  {
    name: "without a folder",
    cwd: null,
    files: {
      [`${user}/skills/one/SKILL.md`]: skill(),
      "work/.claude/skills/two/SKILL.md": skill(),
      "more/.claude/skills/three/SKILL.md": skill(),
    },
    launchArgs: "--add-dir ../more --add-dir <dir>/more --plugin-dir ../p",
  },
  {
    name: "what is not a skill",
    files: {
      [`${user}/skills/file.md`]: "x",
      [`${user}/skills/SKILL.md`]: skill(),
      [`${user}/skills/empty/README.md`]: "x",
      [`${user}/skills/deep/er/SKILL.md`]: skill(),
      [`${user}/skills/anthropic-skills/SKILL.md`]: skill(),
      [`${user}/skills/anthropic-skillset/SKILL.md`]: skill(),
      [`${user}/skills/claims/SKILL.md`]: skill("name: Anthropic-Skills:docx"),
      [`${user}/skills/odd name/SKILL.md`]: skill(),
      [`${user}/skills/ spaced /SKILL.md`]: skill(),
      [`${user}/skills/Größe/SKILL.md`]: skill(),
      [`${user}/skills/_a/SKILL.md`]: skill(),
      [`${user}/skills/B/SKILL.md`]: skill(),
      [`${user}/skills/b/SKILL.md`]: skill("name: other"),
      [`${user}/skills/linked`]: { link: "<dir>/elsewhere/real" },
      [`${user}/skills/broken`]: { link: "<dir>/elsewhere/gone" },
      "elsewhere/real/SKILL.md": skill(),
    },
  },
  {
    name: "switched",
    files: {
      ...settings({ skillOverrides: { a: "off", b: "user-invocable-only", c: "name-only", d: "off" } }),
      "work/.claude/settings.json": '{"skillOverrides": {"d": "on",}, /* c */ }',
      "work/.claude/settings.local.json": '{"skillOverrides": {"c": true, "a": "on"}}',
      "managed/managed-settings.json": '{"skillOverrides": {"e": "off"}}',
      ...Object.fromEntries(
        ["a", "b", "c", "d", "e", "f"].map((name) => [`${user}/skills/${name}/SKILL.md`, skill()]),
      ),
    },
  },
  {
    name: "settings of the repository",
    cwd: "work/sub",
    files: {
      "work/.git/HEAD": "x",
      "work/.claude/settings.json": '{"skillOverrides": {"a": "off"}}',
      "work/.claude/settings.local.json": '{"skillOverrides": {"b": "off"}}',
      "work/sub/.claude/settings.local.json": '{"skillOverrides": {"b": "on", "c": "off"}}',
      ...Object.fromEntries(["a", "b", "c"].map((name) => [`${user}/skills/${name}/SKILL.md`, skill()])),
    },
  },
  {
    name: "another home",
    homePath: "~/other",
    files: {
      [`${user}/skills/a/SKILL.md`]: skill(),
      "home/other/skills/b/SKILL.md": skill(),
    },
  },
  {
    name: "another home in the environment",
    env: { CLAUDE_CONFIG_DIR: "conf" },
    files: { [`${user}/skills/a/SKILL.md`]: skill(), "work/conf/skills/b/SKILL.md": skill() },
  },
  {
    name: "inline plugins",
    launchArgs: "--plugin-dir ../plugins --plugin-dir <dir>/single",
    env: { CLAUDE_CODE_PLUGIN_DIRS: "relative: ~/mine :<dir>/off:<dir>/on:<dir>/managed-one" },
    files: {
      ...settings({ enabledPlugins: { "on@inline": true, "Second@inline": false } }),
      "managed/managed-settings.json": '{"enabledPlugins": {"locked@market": false}}',
      [`plugins/first/${manifest}`]: plugin({ name: "First" }),
      "plugins/first/skills/a/SKILL.md": skill("name: not-this"),
      "plugins/first/skills/b c/SKILL.md": skill(),
      "plugins/first/skills/😀/SKILL.md": skill(),
      [`plugins/second/${manifest}`]: plugin({ name: "Second" }),
      "plugins/second/skills/a/SKILL.md": skill(),
      [`plugins/broken/${manifest}`]: '{"name": 3}',
      "plugins/broken/skills/a/SKILL.md": skill(),
      "plugins/without/skills/a/SKILL.md": skill(),
      "single/SKILL.md": skill("name: single:The Name"),
      "home/mine/skills/m/SKILL.md": skill(),
      [`off/${manifest}`]: plugin({ name: "off", defaultEnabled: false }),
      "off/skills/a/SKILL.md": skill(),
      [`on/${manifest}`]: plugin({ name: "on", defaultEnabled: false }),
      "on/skills/a/SKILL.md": skill(),
      [`managed-one/${manifest}`]: plugin({ name: "LOCKED" }),
      "managed-one/skills/a/SKILL.md": skill(),
    },
  },
  {
    name: "inline plugins from the settings",
    env: { CLAUDE_CODE_PLUGIN_DIRS: "<dir>/one" },
    files: {
      ...settings({ env: { CLAUDE_CODE_PLUGIN_DIRS: "<dir>/two" } }),
      "one/skills/a/SKILL.md": skill(),
      "two/skills/a/SKILL.md": skill(),
    },
  },
  {
    name: "skills a plugin declares",
    launchArgs: "--plugin-dir ../p --plugin-dir ../q --plugin-dir ../r --plugin-dir ../s",
    files: {
      [`p/${manifest}`]: plugin({
        name: "p",
        skills: ["./extra", "../outside", "./link-out", "./link-in", "./gone", "./one"],
      }),
      "p/skills/a/SKILL.md": skill(),
      "p/extra/b/SKILL.md": skill(),
      "p/one/SKILL.md": skill("name: p:chosen"),
      "outside/c/SKILL.md": skill(),
      "p/link-out": { link: "<dir>/outside" },
      "p/link-in": { link: "<dir>/p/inner" },
      "p/inner/d/SKILL.md": skill(),
      [`q/${manifest}`]: plugin({ name: "q", skills: "./" }),
      "q/SKILL.md": skill("name: q-name"),
      [`r/${manifest}`]: plugin({ name: "r" }),
      "r/SKILL.md": skill(),
      [`s/${manifest}`]: plugin({ name: "s", skills: null }),
      "s/SKILL.md": skill(),
    },
  },
  {
    name: "installed plugins",
    files: {
      ...settings({
        enabledPlugins: {
          "a@m": true, "b@m": true, "c@m": false, "d@m": true, "e@m": true, "f@m": { version: 1 },
          "g@m": true, "h@m": true, noat: true,
        },
      }),
      ...installed({
        "a@m": [{ scope: "user", installPath: cached("a") }],
        "b@m": [
          { scope: "project", projectPath: "<dir>/other", installPath: cached("b1") },
          { scope: "nowhere", installPath: cached("b1") },
          { scope: "local", projectPath: "<dir>/work", installPath: cached("gone") },
          { scope: "project", projectPath: "<dir>/work", installPath: cached("b2") },
        ],
        "c@m": [{ scope: "user", installPath: cached("a") }],
        "d@m": [{ scope: "managed", installPath: cached("d") }],
        "e@m": [{ scope: "user", installPath: cached("gone") }],
        "f@m": [{ scope: "user", installPath: cached("a") }],
        "g@m": [{ scope: "project", installPath: cached("a") }],
        "h@m": [{ scope: "user", installPath: "../relative" }],
        noat: [{ scope: "user", installPath: cached("noat") }],
      }),
      [`${user}/plugins/cache/a/skills/s/SKILL.md`]: skill("disable-model-invocation: yes"),
      [`${user}/plugins/cache/b1/skills/one/SKILL.md`]: skill(),
      [`${user}/plugins/cache/b2/skills/two/SKILL.md`]: skill(),
      [`${user}/plugins/cache/d/${manifest}`]: plugin({ name: "dee" }),
      [`${user}/plugins/cache/d/skills/s/SKILL.md`]: skill("user-invocable: no"),
      [`${user}/plugins/cache/noat/skills/s/SKILL.md`]: skill(),
      "relative/skills/s/SKILL.md": skill(),
    },
  },
  {
    name: "a broken list of plugins",
    files: {
      ...settings({ enabledPlugins: { "a@m": true } }),
      ...installed({ "a@m": [{ scope: "user", installPath: cached("a") }], "b@m": {} }),
      [`${user}/plugins/cache/a/skills/s/SKILL.md`]: skill(),
    },
  },
  {
    name: "plugins in another folder",
    env: { CLAUDE_CODE_PLUGIN_CACHE_DIR: "~/store" },
    files: {
      ...settings({ enabledPlugins: { "a@m": true } }),
      "home/store/installed_plugins.json": JSON.stringify({
        plugins: { "a@m": [{ scope: "user", installPath: "<dir>/home/store/a" }] },
      }),
      "home/store/a/skills/s/SKILL.md": skill(),
    },
  },
  {
    name: "a plugin of the repository, in a worktree",
    cwd: "tree/sub",
    files: {
      ...settings({ enabledPlugins: { "a@m": true, "b@m": true } }),
      ...installed({
        "a@m": [{ scope: "project", projectPath: "<dir>/main/deep", installPath: cached("a") }],
        "b@m": [{ scope: "project", projectPath: "<dir>/other", installPath: cached("a") }],
      }),
      [`${user}/plugins/cache/a/skills/s/SKILL.md`]: skill(),
      "main/.git/worktrees/tree/commondir": "../..\n",
      "main/.git/worktrees/tree/gitdir": "<dir>/tree/.git\n",
      "main/deep/x": "",
      "other/.git/x": "",
      "tree/.git": "gitdir: <dir>/main/.git/worktrees/tree\n",
      "tree/sub/x": "",
    },
  },
  {
    name: "a worktree that says so itself",
    cwd: "tree",
    files: {
      ...settings({ enabledPlugins: { "a@m": true } }),
      ...installed({
        "a@m": [{ scope: "project", projectPath: "<dir>/main", installPath: cached("a") }],
      }),
      [`${user}/plugins/cache/a/skills/s/SKILL.md`]: skill(),
      "main/.git/worktrees/tree/commondir": "../..\n",
      "main/.git/worktrees/tree/gitdir": "<dir>/another/.git\n",
      "another/.git": "x",
      "tree/.git": "gitdir: <dir>/main/.git/worktrees/tree\n",
    },
  },
  {
    name: "marketplaces",
    files: {
      ...settings({
        enabledPlugins: { "a@local": true, "b@local": true, "c@local": true, "d@far": true, "e@local": true, "f@odd": true },
      }),
      ...installed(
        Object.fromEntries(
          ["a@local", "b@local", "c@local", "d@far", "e@local", "f@odd"].map((key) => [
            key,
            [{ scope: "user", installPath: cached(key[0]) }],
          ]),
        ),
      ),
      [`${user}/plugins/known_marketplaces.json`]: JSON.stringify({
        local: { source: { source: "directory", path: "x" }, installLocation: "<dir>/market" },
        far: { source: { source: "github" }, installLocation: "<dir>/market" },
        odd: { source: "directory", installLocation: "<dir>/market" },
      }),
      "market/.claude-plugin/marketplace.json": JSON.stringify({
        plugins: [
          { name: "a", source: "./plugins/a" },
          { name: "a", source: "./plugins/b" },
          { name: "b", source: "../b" },
          { name: "c", source: "./", skills: ["./c-skills", "./"] },
          { name: "d", source: ".", skills: "./only" },
          { name: "e", source: { source: "github" } },
          { name: "f", source: "./plugins/a", skills: 3 },
          "x",
        ],
      }),
      "market/plugins/a/skills/live/SKILL.md": skill(),
      "market/c-skills/x/SKILL.md": skill(),
      "market/skills/whole/SKILL.md": skill(),
      "b/skills/outside/SKILL.md": skill(),
      ...Object.fromEntries(
        ["a", "b", "c", "d", "e", "f"].map((name) => [
          `${user}/plugins/cache/${name}/skills/cached/SKILL.md`,
          skill(),
        ]),
      ),
      [`${user}/plugins/cache/d/only/o/SKILL.md`]: skill(),
    },
  },
  ...[
    { name: "of the account", files: { "home/.claude.json": { organizationUuid: org, accountUuid: account } } },
    {
      name: "of the account, hidden",
      files: { "home/.claude.json": { organizationUuid: org, accountUuid: account } },
      settings: { syncClaudeAiPlugins: false, syncClaudeAiSkills: false },
    },
    {
      name: "of the account, hidden by the project",
      files: { "home/.claude.json": { organizationUuid: org, accountUuid: account } },
      project: { syncClaudeAiPlugins: false, syncClaudeAiSkills: false },
    },
    { name: "of nobody", files: {} },
    { name: "of an account in the environment", files: {}, env: { CLAUDE_CODE_ORGANIZATION_UUID: org, CLAUDE_CODE_ACCOUNT_UUID: account } },
    {
      name: "of a token",
      files: { "home/.claude.json": { organizationUuid: org, accountUuid: "x" } },
      env: { CLAUDE_CODE_OAUTH_TOKEN: "t", CLAUDE_CODE_ACCOUNT_UUID: account },
    },
    { name: "of an account without an id", files: { "home/.claude.json": { organizationUuid: org } } },
    { name: "of a configuration elsewhere", files: { "home/.claude.json": { organizationUuid: org, accountUuid: account } }, env: { CLAUDE_CONFIG_DIR: "<dir>/home/.claude" } },
  ].map(({ files, settings: own = {}, project, ...one }) => ({
    ...one,
    name: `synced ${one.name}`,
    files: {
      ...Object.fromEntries(
        Object.entries(files).map(([name, oauthAccount]) => [name, JSON.stringify({ oauthAccount })]),
      ),
      ...settings({
        ...own,
        enabledPlugins: { "taken@m": true, "Switched@synced": false },
        skillOverrides: { docx: "off", "anthropic-skills:pdf": "user-invocable-only" },
      }),
      ...(project ? { "work/.claude/settings.json": JSON.stringify(project) } : {}),
      ...installed({ "taken@m": [{ scope: "user", installPath: cached("taken") }] }),
      [`${user}/plugins/cache/taken/skills/own/SKILL.md`]: skill(),
      [`${user}/skills/synced/.bucket-${bucket}`]: "",
      [`${user}/skills/synced/${bucket}/docx/SKILL.md`]: skill(),
      [`${user}/skills/synced/${bucket}/pdf/SKILL.md`]: skill(),
      [`${user}/skills/synced/${bucket}/odd name/SKILL.md`]: skill(),
      [`${user}/plugins/synced/.bucket-${bucket}`]: "",
      [`${user}/plugins/synced/${bucket}/manifest.json`]: JSON.stringify({
        plugins: [
          { pluginId: "1", name: "One:two. " },
          { pluginId: "2", name: "Taken" },
          { pluginId: "3", name: "later", generation: 3 },
          { pluginId: "4", name: "early", generation: 1 },
          { pluginId: "5", name: "switched" },
          { pluginId: "6", name: ".hidden" },
          { name: "none" },
          { pluginId: "7", name: "LATER" },
        ],
      }),
      ...Object.fromEntries(
        ["One_two", "Taken", "later~g3", "early", "switched", ".hidden", "none", "LATER"].map(
          (name) => [`${user}/plugins/synced/${bucket}/${name}/skills/s/SKILL.md`, skill()],
        ),
      ),
    },
  })),
];

const known = {
  review: { path: "/s/review/SKILL.md" },
  ship: { path: "/s/ship/SKILL.md", userInvocationOnly: true },
  "p:lint": { path: "/s/lint/SKILL.md" },
  "20k": { path: "/s/20k/SKILL.md" },
  "3d": { path: "/s/3d/SKILL.md" },
};
const messages = [
  "",
  "plain",
  "$review",
  "$review ",
  " $review this",
  "$review\nthis",
  "$review, please",
  "$review.",
  "$review…",
  "please $review",
  "please $review this file",
  "please ($review) this",
  "please **$review** this",
  "*$review*",
  "~~$review~~ x",
  "x$review",
  "$review$ship",
  "$review $ship",
  "$ship then $review then $ship",
  "$ship and $ship then $review",
  "$ship then $review it",
  "\"$review\"",
  "$review\"",
  "$review)”",
  "$review-x",
  "$review:",
  "$review::",
  "$review: this",
  "$review:x",
  "$p:lint now",
  "$p:lint:more",
  "$p",
  "$unknown",
  "$unknown and $review",
  "$20k",
  "$20k is a lot",
  "$3d",
  "$3d model",
  "$20",
  "$20-30k",
  "$20k-x",
  "$20k:x",
  "$1e5",
  "$5m",
  "$5mn",
  "$5mnx",
  "$-review",
  "$_review",
  "$ review",
  "€review",
  "£review it",
  "、$review。",
  "读$review",
  "读，$review，读",
  "؟$review؟",
  "$review/x",
  "$review@x",
  "a\u00a0$review\u00a0b",
  "a\u0085$review",
  "\ufeff$review",
  "$review *",
  "$review*~.",
  "$review.x",
  "$review.）",
  "/goal use $review",
  "`$review`",
  "'$review'",
  "$review $",
  "$$review",
  "😀 $review 😀",
  "Ultrathink:\n$review it",
];

const fixture = { scan: [], skills: known, messages: [] };
const root = fs.mkdtempSync(path.join(os.tmpdir(), "talia-skills-"));
try {
  for (const [at, one] of scan.entries()) {
    const dir = path.join(root, `${at}`);
    const here = (text) => text.replaceAll("<dir>", dir);
    for (const name of ["home", "work", "managed"]) fs.mkdirSync(path.join(dir, name), { recursive: true });
    for (const [name, content] of Object.entries(one.files ?? {})) {
      const file = path.join(dir, name);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      if (typeof content === "string") fs.writeFileSync(file, here(content));
      else fs.symlinkSync(here(content.link), file);
    }
    const machine = (it) => it.replace(/^\/etc\/claude-code/, path.join(dir, "managed"));
    const env = Object.fromEntries(Object.entries(one.env ?? {}).map(([k, v]) => [k, here(v)]));
    const cwd = one.cwd === null ? undefined : path.join(dir, one.cwd ?? "work");
    const found = await Effect.runPromise(
      Effect.gen(function* () {
        const real = yield* FileSystem.FileSystem;
        const names = ["exists", "readFileString", "readDirectoryEntries", "realPath"];
        const moved = Object.fromEntries(
          names.map((name) => [name, (it, ...rest) => real[name](machine(it), ...rest)]),
        );
        return yield* discoverClaudeSkills(
          { homePath: one.homePath ?? "", launchArgs: here(one.launchArgs ?? "") },
          cwd,
          env,
        ).pipe(Effect.provideService(FileSystem.FileSystem, { ...real, ...moved }));
      }).pipe(
        Effect.provideService(HostProcess.HomeDirectory, path.join(dir, "home")),
        Effect.provide(NodeServices.layer),
      ),
    );
    const text = JSON.stringify(found).replaceAll(dir, "<dir>");
    fixture.scan.push({
      ...one,
      skills: JSON.parse(text.replaceAll("/etc/claude-code", "<dir>/managed")),
    });
  }
} finally {
  fs.rmSync(root, { recursive: true });
}
const skills = new Map(Object.entries(known));
for (const text of messages) {
  const plans = [0, 8].map((from) => planClaudeSkillDispatch(text, skills, from) ?? null);
  fixture.messages.push({ text, mention: hasClaudeSkillMention(text), plans });
}
fs.writeFileSync(`${crate}tests/fixtures/skills.json`, `${JSON.stringify(fixture, null, 1)}\n`);
