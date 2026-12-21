// Shared by the scripts here: imports upstream's persistence code from the
// pinned checkout. Run them with upstream's Node after
// `. scripts/upstream-env.sh`.
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");

const server = NodePath.join(upstream, "apps/server");
const load = (path) => import(NodeURL.pathToFileURL(NodePath.join(server, path)).href);

export const Effect = await load("node_modules/effect/dist/Effect.js");
export const Layer = await load("node_modules/effect/dist/Layer.js");
export const Schema = await load("node_modules/effect/dist/Schema.js");
export const References = await load("node_modules/effect/dist/References.js");
export const SqlClient = await load("node_modules/effect/dist/sql/SqlClient.js");
export const Contracts = await load("node_modules/@t3tools/contracts/src/index.ts");
export const NodeCrypto = await load("node_modules/@effect/platform-node/dist/NodeCrypto.js");
export const SqlitePersistence = await load("src/persistence/Sqlite.ts");
export const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
export const EffectOutbox = await load("src/orchestration-v2/EffectOutbox.ts");
export const Option = await load("node_modules/effect/dist/Option.js");

const layer = Layer.mergeAll(ProjectionStore.layer, EffectOutbox.layer).pipe(
  Layer.provide(NodeCrypto.layerDigest),
  Layer.provideMerge(SqlitePersistence.layerMemory),
);

/** Runs an effect against a fresh in-memory database, without upstream's log lines. */
export const withStore = (effect) =>
  Effect.runPromise(
    effect.pipe(Effect.provide(layer), Effect.provideService(References.MinimumLogLevel, "Error")),
  );
