// Writes tests/fixtures/skills.json: the skills upstream finds in made-up
// folders, and which of them it offers beside the commands of `agy`.
// `{root}` is a folder of the case's own, `checkout` the project, `home` the
// user's home and `profile` the instance's GEMINI_HOME.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, exposing, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const provider = "apps/server/src/provider";
exposing(`${provider}/AntigravityProvider.ts`, ["offeredSkills"]);
const Skills = await load(`${provider}/Drivers/AntigravitySkills.ts`);
const { offeredSkills } = await load(`${provider}/AntigravityProvider.ts`);

const skill = (front, body = "Body.\n") => `---\n${front}\n---\n${body}`;
const named = (name, description = `About ${name}.`) => skill(`name: ${name}\ndescription: ${description}`);
const json = (value) => JSON.stringify(value);
const U = "home/.gemini/config/skills";
const CLI = "home/.gemini/antigravity-cli/skills";
const P = "checkout/.gemini/skills";
const PLUGINS = "profile/config/plugins";

const test = (name, files, more = {}) => ({ name, files, links: {}, commands: [], version: "1.6.1", ...more });

const cases = [
  test("what a file says of itself", {
    [`${U}/plain/SKILL.md`]: named("plain"),
    [`${U}/by-folder/SKILL.md`]: skill("description: No name."),
    [`${U}/colon/SKILL.md`]: skill("name: colon\ndescription: Use when: a test fails # note"),
    [`${U}/quoted/SKILL.md`]: skill('name: "quoted"\ndescription: \'With: a colon\''),
    [`${U}/block/SKILL.md`]: skill("name: block\ndescription: |\n  Two\n  lines.\n"),
    [`${U}/folded/SKILL.md`]: skill("name: folded\ndescription: >-\n  One\n  line."),
    [`${U}/number/SKILL.md`]: skill("name: 1.50\ndescription: 0x1F"),
    [`${U}/boolean/SKILL.md`]: skill("name: true\ndescription: no"),
    [`${U}/nothing/SKILL.md`]: skill("name: ~\ndescription: null"),
    [`${U}/quoted-null/SKILL.md`]: skill('name: "null"'),
    [`${U}/listed-description/SKILL.md`]: skill("name: listed\ndescription:\n  - a"),
    [`${U}/mapped-name/SKILL.md`]: skill("name:\n  first: a"),
    [`${U}/spaced/SKILL.md`]: skill('name: " spaced "'),
    [`${U}/twice/SKILL.md`]: skill("name: a\nname: b"),
    [`${U}/broken/SKILL.md`]: skill("name: [unclosed"),
    [`${U}/a-list/SKILL.md`]: skill("- one\n- two"),
    [`${U}/a-word/SKILL.md`]: skill("just words"),
    [`${U}/empty/SKILL.md`]: "---\n---\n",
    [`${U}/unclosed/SKILL.md`]: "---\nname: unclosed\n",
    [`${U}/none/SKILL.md`]: "No frontmatter.",
    [`${U}/late/SKILL.md`]: "Intro --- name: x\n---\nrest",
    [`${U}/alias/SKILL.md`]: skill("x: &a anchored\nname: *a"),
    [`${U}/more/SKILL.md`]: skill("name: more\nlicense: MIT\nmetadata:\n  version: 1"),
    [`${U}/cr/SKILL.md`]: "---\r\nname: cr\r\ndescription: Windows.\r\n---\r\n",
    [`${U}/other-case/Skill.md`]: named("other-case"),
    [`${U}/upper-end/SKILL.MD`]: named("upper-end"),
    [`${U}/readme/README.md`]: named("readme"),
  }),
  test("the places and their order", {
    [`${U}/shared/SKILL.md`]: named("shared", "From the config folder."),
    [`${P}/shared/SKILL.md`]: named("shared", "From the project."),
    [`${P}/project/SKILL.md`]: named("project"),
    [`${CLI}/cli/SKILL.md`]: named("cli"),
    [`${CLI}/project/SKILL.md`]: named("project", "Too late."),
    ["checkout/.agents/skills/SKILL.md"]: named("not-a-skill-here"),
    ["checkout/.agents/skills/agents/SKILL.md"]: named("agents"),
    ["checkout/.agent/skills/agent/SKILL.md"]: named("agent"),
    ["home/.agents/skills/ignored/SKILL.md"]: named("ignored"),
  }),
  test("folders of folders, names and order", {
    [`${U}/group/SKILL.md`]: named("group"),
    [`${U}/group/inner/SKILL.md`]: named("inner-of-a-skill"),
    [`${U}/collection/one/SKILL.md`]: named("one"),
    [`${U}/collection/deeper/two/SKILL.md`]: named("two"),
    [`${U}/b (x)/SKILL.md`]: named("same"),
    [`${U}/b x/SKILL.md`]: named("same", "Second."),
    [`${U}/Zeta/SKILL.md`]: named("Zeta"),
    [`${U}/alpha/SKILL.md`]: named("alpha"),
    [`${U}/Éclair/SKILL.md`]: named("Éclair"),
    [`${U}/loose.md`]: named("loose"),
  }),
  test("the profile's own folders", {
    [`${U}/global/SKILL.md`]: named("global"),
    [`${CLI}/global-cli/SKILL.md`]: named("global-cli"),
    ["profile/config/skills/own/SKILL.md"]: named("own"),
    ["profile/antigravity-cli/skills/.keep/x"]: "",
  }),
  test("an empty folder of the profile", { [`${U}/global/SKILL.md`]: named("global"), ["profile/config/skills/"]: null }),
  test("links in the profile", { [`${U}/global/SKILL.md`]: named("global"), ["elsewhere/mine/SKILL.md"]: named("mine"), [`${CLI}/global-cli/SKILL.md`]: named("global-cli") }, {
    links: { "profile/config/skills": "{root}/elsewhere", "profile/antigravity-cli/skills": `{root}/${CLI}` },
  }),
  test("links among the skills", { ["elsewhere/linked/SKILL.md"]: named("linked"), ["elsewhere/file.md"]: named("by-file"), [`${U}/`]: null }, {
    links: { [`${U}/linked`]: "{root}/elsewhere/linked", [`${U}/file/SKILL.md`]: "{root}/elsewhere/file.md", [`${U}/gone`]: "{root}/nowhere", [`${U}/round`]: `{root}/${U}/round` },
  }),
  test("what a skills.json names", {
    ["checkout/.agents/skills.json"]: json({ entries: [{ path: "tools/all" }, { path: "tools/some", include_only: ["a", "b"], exclude: ["b"] }, { path: "tools/file/pick/SKILL.md" }, { path: "~/pack" }], inherits: [{ path: "tools/more.json", exclude: ["no"] }] }),
    ["checkout/.agent/skills.json"]: "[1]",
    ["checkout/tools/more.json"]: json({ inherits: [{ path: "more.json" }, { path: "back.json" }], entries: [{ path: "inherited" }] }),
    ["checkout/tools/back.json"]: json({ inherits: [{ path: "more.json" }], entries: null }),
    ["checkout/tools/inherited/yes/SKILL.md"]: named("yes"),
    ["checkout/tools/inherited/no/SKILL.md"]: named("no"),
    ["checkout/tools/all/x/SKILL.md"]: named("x"),
    ["checkout/tools/some/a/SKILL.md"]: named("a"),
    ["checkout/tools/some/b/SKILL.md"]: named("b"),
    ["checkout/tools/some/c/SKILL.md"]: named("c"),
    ["checkout/tools/file/pick/SKILL.md"]: named("picked"),
    ["home/pack/home-skill/SKILL.md"]: named("home-skill"),
    ["home/.gemini/config/skills.json"]: json({ entries: [{ path: "~/pack" }, { path: "~" + "other" }, { path: "rel" }] }),
    ["home/.gemini/config/rel/beside/SKILL.md"]: named("beside"),
    ["home/.gemini/config/~other/tilde/SKILL.md"]: named("tilde"),
    ["profile/config/skills.json"]: json({ inherits: [{ path: "{root}/home/.gemini/config/skills.json" }] }),
  }),
  test("an agy that takes no tilde", {
    ["home/.gemini/config/skills.json"]: json({ entries: [{ path: "~/pack" }] }),
    ["home/pack/home-skill/SKILL.md"]: named("home-skill"),
    ["home/.gemini/config/~/pack/kept/SKILL.md"]: named("kept"),
  }, { version: "1.5.29" }),
  test("plugins", {
    ["profile/config/config.json"]: json({ plugins: { off: { enabled: false }, forced: { enabled: true } } }),
    [`${PLUGINS}/plain/plugin.json`]: "﻿" + json({ name: "plain", skills: "extra" }),
    [`${PLUGINS}/plain/skills/base/SKILL.md`]: named("base"),
    [`${PLUGINS}/plain/extra/added/SKILL.md`]: named("added"),
    [`${PLUGINS}/first/.antigravity-plugin/plugin.json`]: json({ skills: ["a", "b/SKILL.md"] }),
    [`${PLUGINS}/first/plugin.json`]: json({ skills: ["ignored"] }),
    [`${PLUGINS}/first/a/SKILL.md`]: named("first-a"),
    [`${PLUGINS}/first/b/SKILL.md`]: named("first-b"),
    [`${PLUGINS}/first/ignored/SKILL.md`]: named("ignored"),
    [`${PLUGINS}/second/.gemini-plugin/plugin.json`]: "{",
    [`${PLUGINS}/second/skills/never/SKILL.md`]: named("never"),
    [`${PLUGINS}/off/plugin.json`]: "{}",
    [`${PLUGINS}/off/skills/off/SKILL.md`]: named("off-skill"),
    [`${PLUGINS}/quiet/plugin.json`]: json({ disabled: true }),
    [`${PLUGINS}/quiet/skills/quiet/SKILL.md`]: named("quiet-skill"),
    [`${PLUGINS}/forced/plugin.json`]: json({ disabled: true, skills: null }),
    [`${PLUGINS}/forced/skills/forced/SKILL.md`]: named("forced-skill"),
    [`${PLUGINS}/spec/plugin.json`]: json({ $schema: "https://agent-plugins.org/schemas/1/plugin.json", skills: "extra" }),
    [`${PLUGINS}/spec/skills/spec/SKILL.md`]: named("spec-skill"),
    [`${PLUGINS}/spec/extra/unread/SKILL.md`]: named("unread"),
    [`${PLUGINS}/nameless/skills/nameless/SKILL.md`]: named("nameless-skill"),
  }),
  test("settings of the plugins that do not read", {
    ["profile/config/config.json"]: json({ plugins: { off: { enabled: false }, other: { enabled: "no" } } }),
    [`${PLUGINS}/off/plugin.json`]: "{}",
    [`${PLUGINS}/off/skills/off/SKILL.md`]: named("off-skill"),
  }),
  test("what agy brings along", {
    ["profile/antigravity-acp/builtin/skills/offered/SKILL.md"]: named("offered"),
    ["profile/antigravity-acp/builtin/skills/dormant/SKILL.md"]: named("dormant"),
    ["profile/antigravity-acp/builtin/skills/mine/SKILL.md"]: named("mine", "Built in."),
    [`${U}/mine/SKILL.md`]: named("mine", "The user's."),
  }, { commands: ["offered", "other"] }),
  test("too long a frontmatter", { [`${U}/long/SKILL.md`]: `---\nname: long\ndescription: ${"a".repeat(1_000_001)}\n---\n` }),
  test("too long a list of places", { ["checkout/.agents/skills.json"]: `{"entries":[]}${" ".repeat(1_000_001)}` }),
  test("a long body costs nothing", { [`${U}/long-body/SKILL.md`]: skill("name: long-body", "a".repeat(1_000_001)) }),
];

const out = [];
for (const item of cases) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "skills-")));
  const place = (text) => text.replaceAll("{root}", root);
  for (const [name, text] of Object.entries(item.files)) {
    const file = path.join(root, name);
    fs.mkdirSync(text === null ? file : path.dirname(file), { recursive: true });
    if (text !== null) fs.writeFileSync(file, place(text));
  }
  for (const [name, target] of Object.entries(item.links)) {
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.symlinkSync(place(target), path.join(root, name));
  }
  fs.mkdirSync(path.join(root, "checkout"), { recursive: true });
  const found = await Effect.runPromise(
    Skills.discoverAntigravitySkills({
      cwd: path.join(root, "checkout"),
      userHome: path.join(root, "home"),
      profileDirectory: path.join(root, "profile"),
      expandsHome: item.version >= "1.5.30",
    }).pipe(
      Effect.map((skills) => offeredSkills(skills, item.commands.map((name) => ({ name })))),
      Effect.catchTags({ AntigravitySkillsProbeError: () => Effect.succeed(null) }),
      Effect.provide(NodeServices.layer),
    ),
  );
  const skills = found === null ? null : JSON.parse(JSON.stringify(found).replaceAll(root, "{root}"));
  // Long files are written as how often a letter repeats.
  const files = Object.fromEntries(Object.entries(item.files).map(([name, text]) => {
    const long = text?.match(/(a| )\1{9999,}/);
    return [name, long ? { before: text.slice(0, long.index), letter: long[1], times: long[0].length, after: text.slice(long.index + long[0].length) } : text];
  }));
  out.push({ ...item, files, expected: skills });
  fs.rmSync(root, { recursive: true, force: true });
}
fs.writeFileSync(path.join(crate, "tests/fixtures/skills.json"), `${JSON.stringify(out, null, 1)}\n`);
