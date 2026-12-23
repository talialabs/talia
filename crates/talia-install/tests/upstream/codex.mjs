// Records into expected/codex.json what upstream's installation of its own
// Codex (`CodexInstallation.ts`) does with the packages in fixtures/, which
// this script makes. Nothing is fetched: the HTTP client serves them from
// here, and `codex` is a shell script. `tests/it/codex.rs` compares.
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import * as fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { bare, load } from "../../../talia-codex/tests/oracle/upstream.mjs";

const Effect = await bare("effect/Effect");
const Fiber = await bare("effect/Fiber");
const Layer = await bare("effect/Layer");
const Scope = await bare("effect/Scope");
const Exit = await bare("effect/Exit");
const Stream = await bare("effect/Stream");
const { HttpClient, HttpClientResponse } = await bare("effect/http");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const HostProcess = await bare("@t3tools/shared/HostProcess");
const Installation = await load("apps/server/src/provider/CodexInstallation.ts");
const Manifest = await load("apps/server/src/provider/ModelManifest.ts");

const here = fileURLToPath(new URL("./", import.meta.url));
const fixtures = join(here, "../fixtures/codex");
const expected = join(here, "expected");
fs.mkdirSync(fixtures, { recursive: true });
fs.mkdirSync(expected, { recursive: true });

const TARGET = "x86_64-unknown-linux-musl";
const OLD = "0.160.0";
const NEW = "0.166.0";
const NEXT = "0.170.0";

const script = (body) => `#!/bin/sh\n${body}\n`;
const says = (version) =>
  script(`case "$1" in\n--version) echo 'codex-cli ${version}';;\nesac`);

/** A package of `version`, but for what `change` says. */
function pack(name, version, change = {}) {
  const folder = fs.mkdtempSync(join(tmpdir(), "package-"));
  const files = {
    "codex-package.json": [
      JSON.stringify({ layoutVersion: 1, version, target: TARGET, entrypoint: "bin/codex" }),
      0o644,
    ],
    "bin/codex": [says(version), 0o755],
    "bin/codex-code-mode-host": [script(":"), 0o755],
    "codex-path/rg": [script(":"), 0o755],
    ...change.files,
  };
  for (const [path, entry] of Object.entries(files)) {
    if (!entry) continue;
    fs.mkdirSync(join(folder, path, ".."), { recursive: true });
    fs.writeFileSync(join(folder, path), entry[0]);
    fs.chmodSync(join(folder, path), entry[1]);
  }
  for (const [path, to] of Object.entries(change.links ?? {})) fs.symlinkSync(to, join(folder, path));
  for (const [path, to] of Object.entries(change.hard ?? {})) {
    fs.linkSync(join(folder, to), join(folder, path));
  }
  const names = change.names ?? fs.readdirSync(folder).sort();
  // Names that tar stores only when it is told to, such as one that leads out.
  const renamed = Object.entries(change.renamed ?? {}).flatMap(([from, to]) => [
    "-P",
    `--transform=s,^${from}$,${to},`,
  ]);
  const tar = execFileSync(
    "tar",
    ["--sort=name", "--mtime=@0", "--owner=0", "--group=0", "--numeric-owner", ...renamed, "-cf", "-",
      "-C", folder, ...names],
    { env: { ...process.env, LC_ALL: "C" } },
  );
  const archive = execFileSync("gzip", ["-n"], { input: tar });
  fs.rmSync(folder, { recursive: true, force: true });
  fs.writeFileSync(join(fixtures, `${name}.tar.gz`), archive);
  return archive;
}

const archives = {
  old: pack("old", OLD),
  new: pack("new", NEW),
  next: pack("next", NEXT),
  link: pack("link", NEW, { links: { "codex-path/out": "/etc/hostname" } }),
  "hard-link": pack("hard-link", NEW, { hard: { "codex-path/again": "codex-path/rg" } }),
  dot: pack("dot", NEW, { names: ["."] }),
  "no-host": pack("no-host", NEW, { files: { "bin/codex-code-mode-host": null } }),
  "empty-host": pack("empty-host", NEW, { files: { "bin/codex-code-mode-host": ["", 0o755] } }),
  "plain-rg": pack("plain-rg", NEW, { files: { "codex-path/rg": [script(":"), 0o644] } }),
  "other-version": pack("other-version", NEW, {
    files: {
      "codex-package.json": [
        JSON.stringify({ layoutVersion: 1, version: OLD, target: TARGET, entrypoint: "bin/codex" }),
        0o644,
      ],
    },
  }),
  "other-layout": pack("other-layout", NEW, {
    files: {
      "codex-package.json": [
        JSON.stringify({ layoutVersion: 2, version: NEW, target: TARGET, entrypoint: "bin/codex" }),
        0o644,
      ],
    },
  }),
  "says-other": pack("says-other", NEW, { files: { "bin/codex": [says("9.9.9"), 0o755] } }),
  "ends-badly": pack("ends-badly", NEW, { files: { "bin/codex": [script("exit 3"), 0o755] } }),
  "leads-up": pack("leads-up", NEW, {
    files: { extra: ["x", 0o644] },
    renamed: { extra: "../extra" },
  }),
  absolute: pack("absolute", NEW, {
    files: { extra: ["x", 0o644] },
    renamed: { extra: "/extra" },
  }),
  "empty-part": pack("empty-part", NEW, {
    files: { extra: ["x", 0o644] },
    renamed: { extra: "codex-path//extra" },
  }),
  backslash: pack("backslash", NEW, { files: { "codex-path/a\\b": ["x", 0o644] } }),
  "no-archive": Buffer.from("this is not a package\n".repeat(8)),
};
fs.writeFileSync(join(fixtures, "no-archive.tar.gz"), archives["no-archive"]);

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const pinOf = (name, version, more = {}) => ({
  version,
  target: TARGET,
  url: `http://fixtures/${name}.tar.gz`,
  sha256: sha256(archives[name]),
  archiveBytes: archives[name].length,
  ...more,
});

/** Every file below `root`, with what is in the records. */
function tree(root) {
  const out = [];
  const walk = (at) => {
    for (const name of fs.readdirSync(join(root, at)).sort()) {
      const path = at ? `${at}/${name}` : name;
      const info = fs.lstatSync(join(root, path));
      if (info.isDirectory()) {
        out.push({ path, kind: "folder" });
        walk(path);
        continue;
      }
      const entry = { path, kind: info.isSymbolicLink() ? "link" : "file" };
      if (/(^|\/)(active|\.install-complete)\.json$/.test(path)) {
        entry.text = fs.readFileSync(join(root, path), "utf8");
        entry.mode = (info.mode & 0o777).toString(8);
      }
      out.push(entry);
    }
  };
  if (fs.existsSync(root)) walk("");
  return out;
}

/** A release as an earlier run of upstream left it. */
function seed(base, name, version, { active = true, record = {} } = {}) {
  const directory = join(base, "tools/codex", version);
  fs.mkdirSync(directory, { recursive: true });
  execFileSync("tar", ["-xzf", join(fixtures, `${name}.tar.gz`), "-C", directory]);
  fs.writeFileSync(
    join(directory, ".install-complete.json"),
    JSON.stringify({ version, target: TARGET, sha256: sha256(archives[name]), ...record }),
    { mode: 0o600 },
  );
  if (active) {
    fs.writeFileSync(join(base, "tools/codex/active.json"), JSON.stringify({ version }), {
      mode: 0o600,
    });
  }
}

const running = (state) => ["downloading", "extracting", "verifying"].includes(state.phase);

/**
 * One server on a fresh base folder. `pin` is what it has pinned, `served` what
 * answers its requests, `local` the `codex` on its PATH.
 */
async function server({ pin, served = {}, local, before }, run) {
  const base = fs.mkdtempSync(join(tmpdir(), "codex-base-"));
  before?.(base);
  let path = "";
  if (local) {
    path = join(base, "bin");
    fs.mkdirSync(path);
    fs.writeFileSync(join(path, "codex"), local, { mode: 0o755 });
  }
  const scrub = (value) =>
    value === undefined
      ? undefined
      : JSON.parse(
          JSON.stringify(value)
            .replaceAll(base, "<base>")
            .replaceAll(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<op>"),
        );
  const http = HttpClient.make((request) =>
    Effect.sync(() => {
      const found = served[request.url] ?? archives[request.url.match(/([^/]+)\.tar\.gz$/)?.[1]];
      const response = found
        ? new Response(found, { status: 200 })
        : new Response("not here", { status: 404 });
      return HttpClientResponse.fromWeb(request, response);
    }),
  );
  const current = Effect.succeed(Manifest.BUNDLED_MODEL_MANIFEST);
  const program = Effect.gen(function* () {
    const installation = yield* Installation.makeCodexInstallation({
      baseDir: base,
      releaseAsset: pin,
    }).pipe(
      Effect.provideService(Manifest.ModelManifest, {
        current,
        refresh: current,
        forceRefresh: current,
        refreshOnDemand: current,
        refreshInBackground: Effect.void,
      }),
      Effect.provideService(HostProcess.Platform, "linux"),
      Effect.provideService(HostProcess.Architecture, "x64"),
      Effect.provideService(HostProcess.Environment, { PATH: path }),
      Effect.provideService(HttpClient.HttpClient, http),
    );
    const state = () => Effect.runPromise(installation.state).then(scrub);
    /**
     * The phases an operation goes through, and the state it ends with. `known`
     * names the operation before it, if there was one.
     */
    const follow = (start, known) =>
      Effect.gen(function* () {
        const before = known === undefined ? (yield* installation.state).operationId : known;
        const collected = yield* installation.changes.pipe(
          Stream.takeUntil(
            (state) =>
              state.operationId !== null && state.operationId !== before && !running(state),
          ),
          Stream.runCollect,
          Effect.forkChild({ startImmediately: true }),
        );
        const started = yield* start;
        const states = yield* Fiber.join(collected);
        const phases = [];
        for (const state of Array.from(states)) {
          const said = `${state.phase}: ${state.message}`;
          const own = state.operationId !== null && state.operationId !== before;
          if (own && phases.at(-1) !== said) phases.push(said);
        }
        return { started, phases, ended: yield* installation.state };
      });
    return yield* run({ installation, base, scrub, state, follow });
  });
  const result = await Effect.runPromise(
    program.pipe(
      Effect.scoped,
      Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  );
  const answer = scrub({ ...result, tree: tree(join(base, "tools/codex")) });
  fs.rmSync(base, { recursive: true, force: true });
  return answer;
}

const failure = (effect) =>
  effect.pipe(
    Effect.match({
      onSuccess: () => null,
      onFailure: (error) => ({ operation: error.operation, detail: error.detail }),
    }),
  );

const cases = {};
const record = async (name, options, run) => {
  cases[name] = await server(options, run);
  console.log(name);
};
const installs = ({ installation, follow }) => follow(installation.start);

await record("fresh", { pin: pinOf("new", NEW) }, (it) => installs(it));
await record("wrong-sha", { pin: pinOf("new", NEW, { sha256: "0".repeat(64) }) }, installs);
await record("too-large", { pin: pinOf("new", NEW, { archiveBytes: 10 }) }, installs);
await record("too-small", { pin: pinOf("new", NEW, { archiveBytes: 1e6 }) }, installs);
await record("not-found", { pin: pinOf("new", NEW, { url: "http://fixtures/gone" }) }, installs);
for (const name of Object.keys(archives)) {
  if (!["old", "new", "next"].includes(name)) {
    await record(name, { pin: pinOf(name, NEW) }, installs);
  }
}
await record("again", { pin: pinOf("new", NEW) }, ({ installation, follow }) =>
  Effect.gen(function* () {
    yield* follow(installation.start);
    return yield* follow(installation.start);
  }),
);
await record(
  "there-but-different",
  {
    pin: pinOf("new", NEW),
    before: (base) => seed(base, "new", NEW, { active: false, record: { sha256: "1".repeat(64) } }),
  },
  installs,
);
await record(
  "there-already",
  { pin: pinOf("new", NEW), before: (base) => seed(base, "new", NEW, { active: false }) },
  installs,
);
await record(
  "removed",
  { pin: pinOf("new", NEW) },
  ({ installation, follow, base, scrub, state }) =>
    Effect.gen(function* () {
      yield* follow(installation.start);
      const inside = yield* failure(
        installation.remove([`${base}/tools/codex/${NEW}/bin/codex`]),
      );
      const leased = yield* Effect.scoped(
        installation.acquire().pipe(
          Effect.flatMap((executable) =>
            failure(installation.remove()).pipe(
              Effect.map((refused) => ({ executable, refused })),
            ),
          ),
        ),
      );
      const outside = yield* failure(installation.remove([`${base}/tools/codex`, "/bin/sh"]));
      return { inside, leased, outside, ended: yield* installation.state };
    }),
);
await record(
  "older-than-the-pin",
  { pin: pinOf("new", NEW), before: (base) => seed(base, "old", OLD) },
  ({ follow }) => follow(Effect.void, null),
);
await record(
  "newer-than-the-pin",
  { pin: pinOf("new", NEW), before: (base) => seed(base, "next", NEXT) },
  ({ installation }) =>
    installation.state.pipe(Effect.map((loaded) => ({ loaded }))),
);
await record(
  "broken",
  {
    pin: pinOf("new", NEW),
    before: (base) => {
      seed(base, "new", NEW);
      fs.rmSync(join(base, "tools/codex", NEW, "codex-path/rg"));
    },
  },
  ({ installation }) =>
    Effect.gen(function* () {
      const loaded = yield* installation.state;
      const resolved = yield* failure(installation.resolve());
      return { loaded, resolved };
    }),
);
await record(
  "leftovers",
  {
    pin: pinOf("new", NEW),
    before: (base) => {
      seed(base, "new", NEW);
      seed(base, "old", OLD, { active: false });
      const managed = join(base, "tools/codex");
      for (const name of [".install-long-ago", ".active-long-ago", ".install-now", "kept"]) {
        fs.mkdirSync(join(managed, name));
        fs.writeFileSync(join(managed, name, "file"), "x");
      }
      for (const name of [".install-long-ago", ".active-long-ago", "kept"]) {
        fs.utimesSync(join(managed, name), 1000, 1000);
      }
    },
  },
  ({ installation }) =>
    installation.state.pipe(Effect.map((loaded) => ({ loaded }))),
);

// A newer release than the pin, which npm and GitHub name.
const releases = `https://github.com/openai/codex/releases/download/rust-v${NEXT}`;
const newest = {
  "https://registry.npmjs.org/@openai/codex/latest": JSON.stringify({ version: NEXT }),
  [`${releases}/codex-package_SHA256SUMS`]:
    `${"2".repeat(64)}  other.tar.gz\n${sha256(archives.next)}  codex-package-${TARGET}.tar.gz\n`,
  [`${releases}/codex-package-${TARGET}.tar.gz`]: archives.next,
};
await record("updated", { pin: pinOf("new", NEW), served: newest }, ({ installation, follow }) =>
  Effect.gen(function* () {
    yield* follow(installation.start);
    yield* installation.checkForUpdate;
    const offered = yield* installation.state;
    const updated = yield* follow(installation.start);
    return { offered, ...updated };
  }),
);
await record(
  "updated-while-leased",
  { pin: pinOf("new", NEW), served: newest },
  ({ installation, follow }) =>
    Effect.gen(function* () {
      yield* follow(installation.start);
      yield* installation.checkForUpdate;
      return yield* Effect.scoped(
        installation.acquire().pipe(Effect.flatMap(() => follow(installation.start))),
      );
    }),
);
for (const [name, latest] of [
  ["older-on-npm", { version: "0.100.0" }],
  ["a-preview-on-npm", { version: "0.170.0-alpha.1" }],
]) {
  await record(
    name,
    {
      pin: pinOf("new", NEW),
      served: { "https://registry.npmjs.org/@openai/codex/latest": JSON.stringify(latest) },
    },
    ({ installation, follow }) =>
      Effect.gen(function* () {
        yield* follow(installation.start);
        yield* installation.checkForUpdate;
        return { offered: yield* installation.state };
      }),
  );
}

// A `codex` that the user installed.
const locals = {
  serves: script(`case "$1" in\n--version) echo 'codex-cli ${NEW}';;\nesac`),
  old: script(`case "$1" in\n--version) echo 'codex-cli 0.100.0';;\nesac`),
  preview: script(`case "$1" in\n--version) echo 'codex-cli 0.170.0-alpha.1';;\nesac`),
  "without-an-app-server": script(
    `case "$1" in\n--version) echo 'codex-cli ${NEW}';;\n*) exit 1;;\nesac`,
  ),
};
for (const [name, body] of Object.entries(locals)) {
  await record(
    `local-${name}`,
    { pin: pinOf("new", NEW), local: body },
    ({ installation }) =>
      Effect.gen(function* () {
        const loaded = yield* installation.state;
        const resolved = yield* installation.resolve().pipe(
          Effect.map((found) => ({ source: found.source, version: found.version })),
          Effect.catch((error) => Effect.succeed({ detail: error.detail })),
        );
        return { loaded, resolved };
      }),
  );
}

const pins = Object.fromEntries(
  Object.entries({ new: NEW, old: OLD, next: NEXT }).map(([name, version]) => [
    name,
    { version, sha256: sha256(archives[name]), bytes: archives[name].length },
  ]),
);
/** The releases upstream has pinned, read from its source. */
const source = fs.readFileSync(
  join(process.env.TALIA_UPSTREAM, "apps/server/src/provider/CodexInstallation.ts"),
  "utf8",
);
const table = source.match(/const RELEASES[^=]*= (\{[\s\S]*?\n\});/)[1];
const pinned = Function(`return (${table})`)();
fs.writeFileSync(
  join(expected, "codex.json"),
  `${JSON.stringify({ pins, pinned, cases }, null, 1)}\n`,
);
process.exit(0);
