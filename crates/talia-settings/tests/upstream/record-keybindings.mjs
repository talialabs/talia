// Runs upstream's own keybindings service on the state folders and changes of
// keybinding-cases.mjs and writes what it does to keybindings.json. What a
// first start writes, and the digest of the defaults, are also what talia
// uses, so they are copied into src/. Started by record.sh.

import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { cases } from "./keybinding-cases.mjs";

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
const Schema = await importPackage("effect/Schema");
const Stream = await importPackage("effect/Stream");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const contracts = await importFile("packages/contracts/src/index.ts");
const shared = await importFile("packages/shared/src/keybindings.ts");
const ServerConfig = await importFile("apps/server/src/config.ts");
const Keybindings = await importFile("apps/server/src/keybindings.ts");

const FILES = ["keybindings.json", "keybindings-migrations"];
const DIGEST = shared.KEYBINDINGS_DEFAULTS_DIGEST;

const rpc = (method) => contracts.WsRpcGroup.requests.get(method);
const jsonCodec = (schema) => Schema.toCodecJson(schema);
const encodeEvent = Schema.encodeSync(jsonCodec(contracts.ServerConfigStreamEvent));
const encodeResolved = Schema.encodeSync(jsonCodec(contracts.ResolvedKeybindingsConfig));

// The lists are long and repeat each other, so a resolved rule is recorded as
// its number in `rules`, and a file as the numbers of its pieces in `chunks`
// (split before the end of each entry).
const table = () => {
  const entries = [];
  const numbers = new Map();
  const intern = (value) => {
    const key = JSON.stringify(value);
    if (!numbers.has(key)) numbers.set(key, entries.push(value) - 1);
    return numbers.get(key);
  };
  return { entries, intern };
};
const rules = table();
const chunks = table();
const numbered = (state) => ({ ...state, keybindings: state.keybindings.map(rules.intern) });
const SPLIT = "\n  }";
const packed = (text) => (text === null ? null : text.split(SPLIT).map(chunks.intern));
const packedFiles = (files) =>
  Object.fromEntries(Object.entries(files).map(([name, text]) => [name, packed(text)]));

const writeState = (stateDir, files) => {
  for (const [name, contents] of Object.entries(files)) {
    const path = NodePath.join(stateDir, name);
    if (contents === null) {
      NodeFS.rmSync(path, { force: true });
      continue;
    }
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, contents);
  }
};

const readState = (stateDir) =>
  Object.fromEntries(
    FILES.map((name) => {
      const path = NodePath.join(stateDir, name);
      const isFile = NodeFS.existsSync(path) && NodeFS.statSync(path).isFile();
      return [name, isFile ? NodeFS.readFileSync(path, "utf8") : null];
    }),
  );

// `compactKeybindingsResult` of ws.ts, which is not exported.
const compactResult = (result, input) => {
  if (input.overridesOnly !== true || input.keybindingsDefaultsDigest !== DIGEST) return result;
  const extracted = shared.extractKeybindingOverrides(result.keybindings);
  return extracted === result.keybindings
    ? result
    : { ...result, keybindings: extracted, overridesOnly: true };
};

const call = (keybindings, { method, payload }) =>
  Effect.suspend(() => {
    const input = Schema.decodeUnknownSync(jsonCodec(rpc(method).payloadSchema))(payload);
    const change =
      method === "server.upsertKeybinding"
        ? keybindings.upsertKeybindingRule(input)
        : keybindings.removeKeybindingRule(input);
    return change.pipe(
      Effect.map((result) => ({
        result: numbered(
          Schema.encodeSync(jsonCodec(rpc(method).successSchema))(compactResult(result, input)),
        ),
      })),
      Effect.catch((error) =>
        Effect.succeed({ error: Schema.encodeSync(jsonCodec(rpc(method).errorSchema))(error) }),
      ),
    );
  }).pipe(Effect.catchDefect((defect) => Effect.succeed({ defect: String(defect.message) })));

/** The `keybindings` and `issues` of the config stream's snapshot. */
const configState = (keybindings) =>
  keybindings.loadConfigState.pipe(
    Effect.map((state) =>
      numbered(
        encodeEvent({ version: 1, type: "keybindingsUpdated", payload: state }).payload,
      ),
    ),
  );

const run = async ({ name, files, steps = [] }) => {
  const base = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "keys-")));
  const stateDir = NodePath.join(base, "userdata");
  NodeFS.mkdirSync(stateDir, { recursive: true });
  writeState(stateDir, files);
  const runtime = ManagedRuntime.make(
    Keybindings.layer.pipe(
      Layer.provideMerge(ServerConfig.layerTest(base, base)),
      Layer.provideMerge(NodeServices.layer),
      Layer.provide(Logger.layer([])),
    ),
  );
  try {
    const record = await runtime.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const keybindings = yield* Keybindings.Keybindings;
          const failed = yield* keybindings.start.pipe(
            Effect.as(false),
            Effect.catch(() => Effect.succeed(true)),
          );
          const after = readState(stateDir);
          const state = yield* configState(keybindings);

          let told = [];
          const changes = yield* keybindings.subscribeChanges;
          yield* Stream.runForEach(changes, (payload) =>
            Effect.sync(() => {
              const event = encodeEvent({ version: 1, type: "keybindingsUpdated", payload });
              told.push(numbered(event.payload));
            }),
          ).pipe(Effect.forkScoped);

          const done = [];
          for (const action of steps) {
            let outcome = {};
            told = [];
            if (action.write !== undefined) {
              writeState(stateDir, { "keybindings.json": action.write });
              // The watcher reloads after its debounce.
              yield* Effect.sleep("600 millis");
            } else {
              outcome = yield* call(keybindings, action);
              yield* Effect.sleep("300 millis");
            }
            const file = packed(readState(stateDir)[FILES[0]]);
            const shown =
              action.write === undefined ? action : { write: packed(action.write) };
            done.push({ action: shown, ...outcome, events: told, file });
          }
          return { failed, after, state, steps: done };
        }),
      ).pipe(Effect.provide(Logger.layer([]))),
    );
    const recorded = { name, files: packedFiles(files), ...record, after: packedFiles(record.after) };
    // Errors name the file.
    return JSON.parse(JSON.stringify(recorded).replaceAll(base, "<base>"));
  } finally {
    await runtime.dispose();
    NodeFS.rmSync(base, { recursive: true, force: true });
  }
};

// What a first start on an empty folder writes.
const first = await run({ name: "first", files: {} });
const firstFiles = Object.fromEntries(
  Object.entries(first.after).map(([name, ids]) => [
    name,
    ids.map((id) => chunks.entries[id]).join(SPLIT),
  ]),
);

const all = [{ name: "empty-folder", files: {} }];
const lateIds = firstFiles[FILES[1]].split("\n").filter((line) => line.length > 0);
all.push(
  { name: "all-recorded", files: { [FILES[1]]: `${[...lateIds].reverse().join("\n")}\n` } },
  { name: "some-recorded", files: { [FILES[1]]: `${lateIds[1]}\nsomething-else\n\n` } },
  {
    name: "repeated-and-unended",
    files: { [FILES[1]]: `b\r\n${lateIds[0]}\nb\r\n${lateIds[0]}` },
  },
  { name: "record-is-a-folder", files: { [`${FILES[1]}/inside`]: "" } },
  { name: "second-start", files: firstFiles },
  ...cases({ defaults: shared.DEFAULT_KEYBINDINGS, digest: DIGEST }),
);

const recorded = [];
for (const testCase of all) recorded.push(await run(testCase));

// One rule, chunk or case a line.
const lines = (values) => `[\n${values.map((value) => JSON.stringify(value)).join(",\n")}\n]`;
NodeFS.writeFileSync(
  NodePath.join(here, "keybindings.json"),
  `{"digest":${JSON.stringify(DIGEST)},\n"rules":${lines(rules.entries)},\n"chunks":${lines(
    chunks.entries,
  )},\n"cases":${lines(recorded)}}\n`,
);
const source = NodePath.join(here, "../../src");
NodeFS.writeFileSync(NodePath.join(source, "default-keybindings.json"), firstFiles[FILES[0]]);
NodeFS.writeFileSync(NodePath.join(source, "keybindings-defaults-digest"), `${DIGEST}\n`);
