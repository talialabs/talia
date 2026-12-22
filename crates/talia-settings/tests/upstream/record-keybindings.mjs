// Starts upstream's own keybindings service on the state folders below and
// writes the files it leaves to keybindings-start.json. The files of a first
// start on an empty folder are also the ones talia writes, so they are copied
// into src/. Started by record.sh.

import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const ServerConfig = await importFile("apps/server/src/config.ts");
const Keybindings = await importFile("apps/server/src/keybindings.ts");

const CONFIG = "keybindings.json";
const MIGRATIONS = "keybindings-migrations";

const readState = (stateDir) =>
  Object.fromEntries(
    [CONFIG, MIGRATIONS].map((name) => {
      const path = NodePath.join(stateDir, name);
      const isFile = NodeFS.existsSync(path) && NodeFS.statSync(path).isFile();
      return [name, isFile ? NodeFS.readFileSync(path, "utf8") : null];
    }),
  );

/** The files after `start`, and whether it failed. */
const start = async (files) => {
  const base = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "keys-")));
  const stateDir = NodePath.join(base, "userdata");
  NodeFS.mkdirSync(stateDir, { recursive: true });
  for (const [name, contents] of Object.entries(files)) {
    const path = NodePath.join(stateDir, name);
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, contents);
  }
  const runtime = ManagedRuntime.make(
    Keybindings.layer.pipe(
      Layer.provideMerge(ServerConfig.layerTest(base, base)),
      Layer.provideMerge(NodeServices.layer),
      Layer.provide(Logger.layer([])),
    ),
  );
  try {
    const failed = await runtime.runPromise(
      Effect.gen(function* () {
        const keybindings = yield* Keybindings.Keybindings;
        return yield* keybindings.start.pipe(
          Effect.as(false),
          Effect.catch(() => Effect.succeed(true)),
        );
      }),
    );
    return { failed, after: readState(stateDir) };
  } finally {
    await runtime.dispose();
    NodeFS.rmSync(base, { recursive: true, force: true });
  }
};

const first = await start({});
const written = first.after[CONFIG];
const lateIds = first.after[MIGRATIONS].split("\n").filter((line) => line.length > 0);
const reversed = [...lateIds].reverse();

// Only folders without keybindings.json, and the one a first start leaves.
const cases = {
  "empty-folder": {},
  "all-recorded": { [MIGRATIONS]: `${reversed.join("\n")}\n` },
  "some-recorded": { [MIGRATIONS]: `${lateIds[1]}\nsomething-else\n\n` },
  "repeated-and-unended": { [MIGRATIONS]: `b\r\n${lateIds[0]}\nb\r\n${lateIds[0]}` },
  "record-is-a-folder": { [`${MIGRATIONS}/inside`]: "" },
  "second-start": first.after,
};

const recorded = [];
for (const [name, files] of Object.entries(cases)) {
  recorded.push({ name, files, ...(await start(files)) });
}

NodeFS.writeFileSync(
  NodePath.join(here, "keybindings-start.json"),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
NodeFS.writeFileSync(NodePath.join(here, "../../src/default-keybindings.json"), written);
NodeFS.writeFileSync(
  NodePath.join(here, "../../src/late-keybinding-ids"),
  first.after[MIGRATIONS],
);
