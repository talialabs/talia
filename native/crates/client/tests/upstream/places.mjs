// Writes expected/places.json: what the redesigned web app's own code says about the message field's
// `@`, `/` and `$` (the trigger at a caret, the link of a path, how commands and skills rank) and
// about a project's actions and the addresses they serve at.
// Needs `. scripts/upstream-env.sh`, then `node places.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");

const TEXTS = [
  "", "@", "@src", "look at @src/ma", "a @", "email@host", "(@src", "请看，@src", "@src，@lib", "@ｓｒｃ",
  "@table.tsx:266-271", "@terminal-1:12", "@a:1b", "@a:12)", "@:12", "x@:1", "@a::12", "@a:1-", "@a:1-2/",
  "/", "/mod", "/model now", "say /co", "  /compact", "/src/a.ts", "/usr/bin", "//", "/a\\b",
  "$", "$rev", "use $re", "$5", "$9.99", "$10k", "$10bn", "$10mn.", "$1,000+", "$5+tax", "$20/month",
  "$3/1M", "$8/user/month", "$5-10", "$5-", "$20/", "$5e3", "$5e", "($5)", "€rev", "€40", "$.5",
  "$5%", "$10k…", "$1.2bn)", "#12", "#fix", "a#1", "#", "see #", "(#12", "x(#12", "((#a", "#-x", "#_x", "#a_b-c", "#é1", "#12.",
  "##1", "a##1", "请看，#12", "#1#2", "$#1", "@#1", "[#3", "{#3", "（#3", "\"#3", "#한글", "/a #3", "#a/b", "请用，$review", "a$b", "\n@x", "a\t/b", "line\n$sk",
  "@a b", "@a\u00a0b", "word", "@@x", "$$x", "@$x", "$@x",
];

const PROJECT_FILES = [
  "{}", "[]", "", "{", "null", '{"scripts": []}', '{"scripts": null}', '{"scripts": {}}',
  '{"scripts": [{"name": "Test", "command": "cargo test"}]}',
  '\ufeff{"scripts": [{"name": " padded ", "command": "  c  ", "icon": "lint"}]}',
  '{// one\n"scripts": [/* two */ {"name": "a", "command": "echo // not a comment /* nor */",},],}',
  '{"scripts": [{"name": "a", "command": "b"}] /* never closed',
  '{"scripts": [,]}', '{,}', '{"scripts": [{"name": "a", "command": "b"},,]}', '{"scripts": [{"name": "a,]", "command": "\\\"}"}]}',
  '{"scripts": [{"name": "a"}]}', '{"scripts": [{"name": "  ", "command": "b"}]}', '{"scripts": [{"name": "a", "command": ""}]}',
  '{"scripts": [{"name": "a", "command": "b", "icon": "rocket"}]}', '{"scripts": [{"name": "a", "command": "b", "async": "no"}]}',
  '{"scripts": [{"name": "a", "command": "b", "previewUrl": ""}]}', '{"scripts": [{"name": "a", "command": "b", "extra": 1}]}',
  '{"extra": true, "scripts": [{"name": "a", "command": "b", "runOnSettle": true}]}',
  `{"scripts": ${JSON.stringify(Array.from({ length: 51 }, (_, i) => ({ name: `n${i}`, command: "c" })))}}`,
];

const PATHS = [
  "src/main.rs", "src", "bin", "src/lib", "Makefile", "README", "readme.md", ".gitignore", ".github",
  "docs/My Folder", "docs/My Folder/a file.md", "a b.txt", "me@example.com", "@scope/pkg",
  "posts.$id.tsx", "(group)/[id]/+page.svelte", "a[1].txt", "[id=integer]/x.ts", "{-$locale}/x.ts",
  "weird*name_.md", "a~b", "a~b/c", "x=y", "x=y/z.ts", "a;b.txt", "a,b.txt", "50%.md", "a#b.md", "q?.md",
  "back\\slash", "dir/back\\slash", "a:b.txt", "dir/a:12", "c:/temp/x", "/home/u/repo", "/srv/x",
  "~/x", "./x", "../x", "a/.../b", "a/…/b", "...", "v1.2", "1.2.3", "archive.tar.gz", "no_extension",
  "café/résumé.pdf", "線性代數/考試.pdf", "a'b.txt", "a!b.txt", "a&b/c.md", "tick`.md", "<x>.md",
  "trailing.", "-dash.md", "node_modules", "a{b}.txt", "\\$5", "space .md", "d/ e",
];

const skill = (name, extra = {}) => ({ name, path: `/s/${name}/SKILL.md`, enabled: true, ...extra });
const SKILLS = [
  skill("review", { description: "Review the diff for bugs", scope: "user" }),
  skill("code-review", { displayName: "Code Review", shortDescription: "Looks at a change" }),
  skill("deploy_app", { description: "Ships the app", scope: "project" }),
  skill("Review", { description: "Again" }),
  skill("off", { enabled: false }),
  skill("agent-only", { userInvocable: false }),
  skill("résumé", { description: "Writes a CV", scope: "repo" }),
  skill("docs", { description: "Writes documentation and reviews it" }),
];
const SKILL_QUERIES = ["", "r", "rev", "review", "code", "cr", "app", "user", "pro", "bug", "doc", "$re", "zz", "é", "ship"];

const COMMANDS = [
  { type: "slash-command", command: "model", description: "Switch response model for this thread" },
  ...["compact", "cost", "init", "review-pr", "security-review", "status"].map((name) => ({
    type: "provider-slash-command",
    provider: "claudeAgent",
    command: { name },
    description: name === "cost" ? "Show the total cost of the session" : `Run ${name}`,
  })),
  ...SKILLS.slice(0, 3).map((one) => ({
    type: "skill",
    provider: "claudeAgent",
    skill: one,
    description: one.description ?? "",
  })),
];
const SLASH_QUERIES = ["", "m", "mo", "co", "cost", "rev", "review", "run", "skill", "ski", "skill:", "skill:dep", "s", "pr", "/st", "zz", "total"];

// What can be written into an action's preview address.
const ADDRESSES = [
  "", "   ", "localhost:5173", " http://localhost:5173 ", "LOCALHOST:3000/a?b#c", "localhost", "127.0.0.1:8080/x",
  "0.0.0.0:8000", "[::1]:4000", "[::]:4000", "app.localhost:3000", "app.localhost.", "127.1:80", "example.com",
  "example.com:8443/path", "http:example.com", "https:/example.com", "http://[fd00::1]:5", "file:///etc/hosts",
  "FILE:/etc/hosts", "javascript:alert(1)", "data:text/html,x", "about:blank", "mailto:a@b.co", "ssh://host",
  "ws://localhost:1", "myapp://open", "std::vector", "re:invent", "//localhost:1", "a b", "http://",
  "localhost:99999", "host:80", "192.168.1.4:3000", "https://user:pw@example.com/a", "HTTP://EXAMPLE.COM/A",
  "xn--nxasmq6b.example", "bücher.example:80", "localhost.:5", "::1", "5173",
];

const HOSTS = [
  "localhost", "LocalHost.", "127.0.0.1", "127.9.9.9", "10.0.0.1", "100.64.0.1", "100.128.0.1", "172.16.0.1",
  "172.32.0.1", "192.168.0.9", "169.254.1.1", "198.18.0.1", "8.8.8.8", "0.0.0.0", "::", "::1", "[::1]",
  "fd00::1", "fe80::1", "2001:db8::1", "::ffff:10.0.0.1", "::ffff:8.8.8.8", "box", "box.local", "home.arpa",
  "nas.home.arpa", "box.tail.ts.net", "example.com", "app.localhost",
];

const dir = mkdtempSync(join(tmpdir(), "places-"));
try {
  for (const path of git("ls-tree", "-r", "--name-only", WEB, "packages/shared/src").toString().split("\n")) {
    if (!path.endsWith(".ts") || path.endsWith(".test.ts")) continue;
    const to = join(dir, path);
    mkdirSync(join(to, ".."), { recursive: true });
    writeFileSync(to, read(path));
  }
  symlinkSync(join(upstream, "packages/shared/node_modules"), join(dir, "packages/shared/node_modules"));
  writeFileSync(join(dir, "packages/shared/package.json"), '{"type":"module"}');
  const shared = join(dir, "packages/shared/src");

  const skills = read("packages/client-runtime/src/providerSkills.ts");
  const helpers = ["providerSkillSearchText", "skillNameKey", "dedupeProviderSkillsByName", "isProviderSkillUserInvocable"]
    .map((name) => skills.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0].replace(/^export /, ""))
    .join("");
  writeFileSync(
    join(shared, "nativeSkills.ts"),
    `${helpers}export { providerSkillSearchText, dedupeProviderSkillsByName, isProviderSkillUserInvocable };\n`,
  );
  const local = (source) =>
    source
      .replaceAll("@t3tools/shared/inlineSkills", "./inlineSkills.ts")
      .replaceAll("@t3tools/shared/searchRanking", "./searchRanking.ts")
      .replaceAll("@t3tools/client-runtime/providerSkills", "./nativeSkills.ts")
      .replaceAll('"../../providerSkillSearch"', '"./nativeSkillSearch.ts"');
  writeFileSync(join(shared, "nativeSkillSearch.ts"), local(read("apps/web/src/providerSkillSearch.ts")));
  writeFileSync(join(shared, "nativeSlashSearch.ts"), local(read("apps/web/src/components/chat/composerSlashCommandSearch.ts")));

  // The words of a clone's banner.
  const labels = read("packages/client-runtime/src/contractLabels.ts");
  const functionOf = (source, name) => source.match(new RegExp(`^export function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0];
  writeFileSync(
    join(shared, "nativeClone.ts"),
    [
      'const msg = (given) => typeof given === "string" ? given : (strings) => strings.join("");\n',
      "const mSource = (words) => words;\n",
      labels.match(/^const PROJECT_CLONE_STAGE_LABELS\b[\s\S]*?\n};\n/m)[0],
      functionOf(labels, "projectCloneStageLabel"),
      functionOf(labels, "projectCloneProgressSummary"),
      functionOf(read("packages/contracts/src/projectClone.ts"), "projectCloneDisplayName"),
    ].join(""),
  );
  const clone = await import(join(shared, "nativeClone.ts"));
  const named = [
    [null, "/home/u/code/beacon"], [{ nameWithOwner: "acme/beacon" }, "/x/y"], [null, "/a/b//"],
    [null, "C:\\code\\beacon"], [null, "\\\\host\\share\\repo"], [null, "/a/back\\slash"], [null, "/"],
  ].map(([repository, destinationPath]) => ({ repository, destinationPath }));
  const progress = ["connecting", "counting", "receiving", "resolving", "checkout"].flatMap((stage) =>
    [
      { percent: null, detail: null },
      { percent: 0, detail: "" },
      { percent: 42, detail: "1.20 MiB | 3.00 MiB/s" },
      { percent: 100, detail: "3.00 MiB/s", stalled: true },
    ].map((rest) => ({ stage, stalled: false, ...rest })),
  );

  const trigger = await import(join(shared, "composerTrigger.ts"));
  const { searchProviderSkills } = await import(join(shared, "nativeSkillSearch.ts"));
  const { searchSlashCommandItems } = await import(join(shared, "nativeSlashSearch.ts"));

  const cases = TEXTS.flatMap((text) => [...new Set([text.length, Math.max(0, text.length - 1), Math.min(2, text.length)])].map((cursor) => ({ text, cursor })));
  const bytes = (text, units) => Buffer.byteLength(text.slice(0, units), "utf8");
  const triggers = cases.map(({ text, cursor }) => {
    const found = trigger.detectComposerTrigger(text, cursor);
    // Offsets as Rust counts them. `:name` is not offered natively.
    const kept = found && text[found.rangeStart] !== ":";
    return {
      text,
      cursor: bytes(text, cursor),
      found: kept
        ? { kind: found.kind, query: found.query, start: bytes(text, found.rangeStart), end: bytes(text, found.rangeEnd) }
        : null,
    };
  });
  const answers = {
    cloneNames: named.map((one) => ({ ...one, name: clone.projectCloneDisplayName(one) })),
    cloneProgress: progress.map((one) => ({ ...one, summary: clone.projectCloneProgressSummary(one) })),
    triggers,
    links: PATHS.map((path) => ({ path, link: trigger.serializeComposerFileLink(path) })),
    skills: SKILLS,
    skillSearch: SKILL_QUERIES.map((query) => ({ query, names: searchProviderSkills(SKILLS, query).map((one) => one.name) })),
    commands: COMMANDS,
    slashSearch: SLASH_QUERIES.map((query) => ({
      query,
      names: searchSlashCommandItems(COMMANDS, query).map((item) =>
        item.type === "skill" ? `$${item.skill.name}` : typeof item.command === "string" ? item.command : item.command.name,
      ),
    })),
  };
  // The actions of a project, from the checkout itself: these files are the same there and in WEB.
  const { resolveProjectScripts } = await import(join(upstream, "packages/shared/src/projectScripts.ts"));
  const { parseT3ProjectFile } = await import(join(upstream, "packages/shared/src/t3ProjectFile.ts"));
  const { buildProjectScript, primaryProjectScript, releaseClaimedRoles } = await import(join(upstream, "apps/web/src/projectScripts.ts"));
  const { projectScriptMenuLabel } = await import(join(upstream, "packages/shared/src/projectScriptsCopy.ts"));
  // Its translation library answers in English once it is set up without a translation.
  const { initializeGT } = await import(join(upstream, "packages/shared/node_modules/gt-i18n/dist/index.mjs"));
  initializeGT({ defaultLocale: "en-US", locales: ["en-US"] });
  const action = (id, extra = {}) => ({ id, name: id, command: `run ${id}`, icon: "play", runOnWorktreeCreate: false, ...extra });
  const lists = { none: undefined, empty: [], one: [action("o")] };
  answers.scripts = [undefined, [], [action("set")]].flatMap((override) =>
    [true, false].flatMap((folded) =>
      [undefined, null, [], [action("legacy")]].flatMap((legacy) =>
        [lists.empty, lists.one].flatMap((own) =>
          [[], [action("everyone")]].map((defaults) => {
            const settings = {
              defaultProjectScripts: defaults,
              projectSettingsFolded: folded,
              projectSettingsOverrides: override === undefined ? {} : { p: { defaultProjectScripts: override } },
              projectScriptOverrides: legacy === undefined ? {} : { p: legacy },
            };
            return { settings, own, shown: resolveProjectScripts(settings, { id: "p", scripts: own }) };
          }),
        ),
      ),
    ),
  );
  answers.projectFiles = PROJECT_FILES.map((text) => {
    const file = parseT3ProjectFile(text);
    return { text, scripts: file && (file.scripts ?? []).map((one) => [one.name, one.command, one.icon ?? "play"]) };
  });
  const flags = [{}, { runOnWorktreeCreate: true }, { runOnSettle: true }, { runOnWorktreeCreate: true, runOnSettle: true }];
  answers.claimed = flags.flatMap((mine) =>
    flags.map((theirs) => {
      const script = action("there", theirs);
      const saved = action("saved", mine);
      return { script, saved, left: releaseClaimedRoles(script, { runOnSettle: false, ...saved }) };
    }),
  );

  const kinds = flags.map((flag, at) => action(`k${at}`, flag));
  const [plain, setup, settle, both] = kinds;
  answers.menus = [[], [plain], [setup], [settle], [both], [settle, setup, plain], [settle, setup], [setup, settle, both]].map((scripts) => ({
    scripts,
    labels: scripts.map((script) => projectScriptMenuLabel(script)),
    primary: primaryProjectScript(scripts)?.id ?? null,
  }));
  const { normalizePreviewUrl } = await import(join(shared, "preview.ts"));
  answers.addresses = ADDRESSES.map((written) => {
    try {
      return { written, opened: normalizePreviewUrl(written), refused: null };
    } catch (error) {
      return { written, opened: null, refused: error.reason };
    }
  });
  const { isPrivateNetworkHost } = await import(join(shared, "hostClassification.ts"));
  answers.hosts = HOSTS.map((host) => ({ host, private: isPrivateNetworkHost(host) }));

  const yes = [false, true];
  const served = [
    { icon: "test", previewUrl: null, autoOpenPreview: false },
    { icon: "build", previewUrl: "http://localhost:5173", autoOpenPreview: false },
    { icon: "debug", previewUrl: "localhost:3000", autoOpenPreview: true },
  ];
  answers.served = served.map((rest) => {
    const input = { name: "n", command: "c", runOnWorktreeCreate: false, waitForSetup: false, runOnSettle: false, stopOnSettle: false, ...rest };
    return { input, script: buildProjectScript("i", input) };
  });
  answers.built = yes.flatMap((runOnWorktreeCreate) =>
    yes.flatMap((waitForSetup) =>
      yes.flatMap((runOnSettle) =>
        yes.map((stopOnSettle) => {
          const input = { name: "n", command: "c", icon: "play", runOnWorktreeCreate, waitForSetup, runOnSettle, stopOnSettle, previewUrl: null, autoOpenPreview: false };
          return { input, script: buildProjectScript("i", input) };
        }),
      ),
    ),
  );

  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/places.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
