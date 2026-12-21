// Imports upstream's code from the pinned checkout. Run the scripts here with
// upstream's Node after `. scripts/upstream-env.sh`.
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");

const server = NodePath.join(upstream, "apps/server");

export const load = (path) => import(NodeURL.pathToFileURL(NodePath.join(server, path)).href);

const effect = (path) => load(`node_modules/effect/dist/${path}.js`);

export const DateTime = await effect("DateTime");
export const Effect = await effect("Effect");
export const Layer = await effect("Layer");
export const Schema = await effect("Schema");
export const References = await effect("References");
export const SqlClient = await effect("sql/SqlClient");
export const NodeServices = await load(
  "node_modules/@effect/platform-node/dist/NodeServices.js",
);
export const NodeCrypto = await load("node_modules/@effect/platform-node/dist/NodeCrypto.js");
export const contracts = await load("node_modules/@t3tools/contracts/src/index.ts");

export const SqlitePersistence = await load("src/persistence/Sqlite.ts");
export const EventSink = await load("src/orchestration-v2/EventSink.ts");
export const EventStore = await load("src/orchestration-v2/EventStore.ts");
export const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
export const codexSupport = await load("src/orchestration-v2/Adapters/CodexAdapterSupport.ts");

/** Upstream's event sink, event log and projection over one database file. */
export const sinkLayer = (filename) =>
  EventSink.layer.pipe(
    Layer.provideMerge(
      Layer.merge(
        EventStore.layer,
        ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layerDigest)),
      ),
    ),
    Layer.provideMerge(SqlitePersistence.layerFromPath(filename)),
    Layer.provide(NodeServices.layer),
  );

/** Runs a program, without upstream's log lines. */
export const run = (program, layer) =>
  Effect.runPromise(
    program.pipe(
      Effect.provide(layer),
      Effect.provideService(References.MinimumLogLevel, "Error"),
    ),
  );
