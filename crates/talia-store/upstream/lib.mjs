// Shared by the scripts here: imports upstream's persistence code from the
// pinned checkout. Run them with upstream's Node after
// `. scripts/upstream-env.sh`.
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");

export const server = NodePath.join(upstream, "apps/server");

const load = (path) => import(NodeURL.pathToFileURL(NodePath.join(server, path)).href);

export const Effect = await load("node_modules/effect/dist/Effect.js");
export const Layer = await load("node_modules/effect/dist/Layer.js");
export const Logger = await load("node_modules/effect/dist/Logger.js");
export const References = await load("node_modules/effect/dist/References.js");
export const SqliteClient = await load("node_modules/@t3tools/shared/src/nodeSqliteClient.ts");
export const Migrations = await load("src/persistence/Migrations.ts");
export const upstreamModule = load;

/** Runs an effect against one database file, without upstream's log lines. */
export const withDatabase = (filename, effect) =>
  Effect.runPromise(
    effect.pipe(
      Effect.provide(SqliteClient.layer({ filename })),
      Effect.provideService(References.MinimumLogLevel, "Error"),
    ),
  );
