// Records into tests/fixtures/homes.json what upstream's CodexHomeLayout.ts
// makes of a shared home and an account's own; `src/home_tests.rs` builds the
// same files and compares. The cases of upstream's CodexHomeLayout.test.ts that
// are not about Windows are among them.
import * as fs from "node:fs";
import * as os from "node:os";
import * as nodePath from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Layout = await load("apps/server/src/provider/Drivers/CodexHomeLayout.ts");
const Effect = await bare("effect/Effect");
const Path = await bare("effect/Path");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const HostProcess = await bare("@t3tools/shared/HostProcess");

const root = fs.mkdtempSync(nodePath.join(os.tmpdir(), "talia-homes-"));
const hide = (value) => JSON.parse(JSON.stringify(value).replaceAll(root, "$ROOT"));

/** Upstream's functions run on Linux here, whatever this machine is. */
const run = (effect) =>
  Effect.runPromise(
    effect.pipe(
      Effect.provideService(HostProcess.HomeDirectory, `${root}/user`),
      Effect.provideService(HostProcess.Platform, "linux"),
      Effect.provide(NodeServices.layer),
      Effect.match({
        onSuccess: (value) => ({ value }),
        onFailure: (error) => ({ error: error.message }),
      }),
    ),
  );

/** `path: "text"` is a file, `null` a folder, `{ link }` a link. */
const build = (files) => {
  fs.rmSync(root, { recursive: true, force: true });
  fs.mkdirSync(root);
  for (const [path, what] of Object.entries(files)) {
    const at = nodePath.join(root, path);
    fs.mkdirSync(nodePath.dirname(at), { recursive: true });
    if (what === null) fs.mkdirSync(at, { recursive: true });
    else if (typeof what === "string") fs.writeFileSync(at, what);
    else fs.symlinkSync(what.link.replaceAll("$ROOT", root), at);
  }
};
const tree = (folder = root, out = {}) => {
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    const at = nodePath.join(folder, entry.name);
    const path = nodePath.relative(root, at);
    if (entry.isSymbolicLink()) out[path] = { link: fs.readlinkSync(at) };
    else if (entry.isDirectory()) {
      out[path] = null;
      tree(at, out);
    } else out[path] = fs.readFileSync(at, "utf8");
  }
  return out;
};

const link = (path) => ({ link: path });
const shared = (name) => link(`$ROOT/shared/${name}`);
const cases = {
  "nothing is there yet": {},
  "state is shared and the login is not": {
    "shared/sessions/one.jsonl": "{}",
    "shared/config.toml": "model",
    "shared/models_cache.json": "shared",
    "shared/models_cache.t3.json": "shared",
    "shared/auth.json": "shared",
    "shared/auth.lock": "",
    "shared/AGENTS.md": "agents",
    "shared/rules": null,
    "shared/log": null,
    "shared/memories": null,
    "shared/tmp": null,
    "shared/.DS_Store": "",
    "shared/.tmp/bundled-marketplaces/openai-bundled": null,
    "shared/state_5.sqlite": "",
    "shared/state_5.sqlite-wal": "",
    "shared/goals_1.SQLITE-shm": "",
    "shared/notes.sqlite.bak": "",
    "own/auth.json": "own",
    "own/auth.lock": "",
    "own/log": null,
    "own/memories/note": "own",
    "own/tmp": null,
    "own/state_5.sqlite": "own",
    "own/models_cache.json": shared("models_cache.json"),
  },
  "old links to what is private now are dropped": {
    "shared/state_5.sqlite": "",
    "shared/auth.lock": "",
    "own/state_5.sqlite": shared("state_5.sqlite"),
    "own/state_5.sqlite-journal": shared("gone"),
    "own/auth.lock": shared("auth.lock"),
    "own/models_cache.t3.json": shared("models_cache.t3.json"),
    "own/models_cache.a.b.json": shared("models_cache.a.b.json"),
  },
  "links that lead elsewhere are turned": {
    "elsewhere/skills/mine/SKILL.md": "mine",
    "elsewhere/config.toml": "mine",
    "shared/config.toml": "model",
    "shared/hooks.json": "{}",
    "own/skills": link("$ROOT/elsewhere/skills"),
    "own/config.toml": link("../elsewhere/config.toml"),
    "own/hooks.json": link("../shared/./hooks.json"),
    "own/extra": link("$ROOT/elsewhere"),
  },
  "a file of the account in the way of a shared one": {
    "shared/config.toml": "model",
    "own/config.toml": "local",
  },
  "a folder of the account in the way of a shared one": {
    "own/sessions/mine.jsonl": "{}",
  },
  "a login that is a link": {
    "shared/auth.json": "shared",
    "own/auth.json": shared("auth.json"),
  },
  "a thread that is being written": {
    "own/thread-writer-locks/one.lock": "",
    "own/thread-writer-locks/.coordination.lock": "",
  },
  "a shared folder that is a file": { "shared/skills": "text" },
  // From here on upstream removes something real; talia leaves it.
  "locks of its own": {
    "shared/.sqlite-maintenance.lock": "",
    "own/.sqlite-maintenance.lock": "",
    "own/mcp-oauth-locks/one.lock": "",
    "own/thread-writer-locks/.coordination.lock": "",
  },
};

const materialized = [];
for (const [name, files] of Object.entries(cases)) {
  build(files);
  const layout = (
    await run(
      Layout.resolveCodexHomeLayout({
        homePath: `${root}/shared`,
        shadowHomePath: `${root}/own`,
      }),
    )
  ).value;
  const { error } = await run(Layout.materializeCodexShadowHome(layout));
  const after = tree();
  // A second time changes nothing.
  await run(Layout.materializeCodexShadowHome(layout));
  if (JSON.stringify(after) !== JSON.stringify(tree())) throw new Error(name);
  // Upstream makes the folders all at once, so how far it gets before it fails
  // is chance.
  const chance = error?.includes("'makeDirectory'");
  materialized.push(hide({ name, files, error: error ?? null, after: chance ? null : after }));
}

const layouts = [];
const envs = [{}, { CODEX_SQLITE_HOME: " " }, { CODEX_SQLITE_HOME: "/custom" }];
for (const [homePath, shadowHomePath] of [
  ["", ""],
  ["~/.codex-main", " "],
  ["", "~/.codex-t3/personal"],
  ["/srv/codex/../main/", "~"],
  ["/srv/main", '/srv/o"dd $`\\ path/'],
]) {
  const { value: layout } = await run(
    Layout.resolveCodexHomeLayout({ homePath, shadowHomePath }),
  );
  const args = (user) =>
    run(Path.Path.pipe(Effect.map((path) => Layout.codexHomeLaunchArgs(path, layout, user))));
  layouts.push(
    hide({
      homePath,
      shadowHomePath,
      shared: layout.sharedHomePath,
      effective: layout.effectiveHomePath ?? null,
      launchArgs: [(await args("")).value, (await args("--search")).value],
      sqlite: envs.map((env) => Layout.withCodexSqliteHome(layout, env).CODEX_SQLITE_HOME ?? null),
    }),
  );
}
fs.rmSync(root, { recursive: true, force: true });
fs.writeFileSync(
  `${crate}tests/fixtures/homes.json`,
  `${JSON.stringify({ materialized, envs, layouts }, null, 1)}\n`,
);
