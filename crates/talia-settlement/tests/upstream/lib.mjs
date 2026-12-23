// Shared by the scripts here: imports upstream's code from the pinned checkout.
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");

const server = NodePath.join(upstream, "apps/server");
export const load = (path) => import(NodeURL.pathToFileURL(NodePath.join(server, path)).href);

export const Effect = await load("node_modules/effect/dist/Effect.js");
export const Layer = await load("node_modules/effect/dist/Layer.js");
export const Schema = await load("node_modules/effect/dist/Schema.js");
export const Stream = await load("node_modules/effect/dist/Stream.js");
export const Queue = await load("node_modules/effect/dist/Queue.js");
export const Option = await load("node_modules/effect/dist/Option.js");
export const DateTime = await load("node_modules/effect/dist/DateTime.js");
export const Deferred = await load("node_modules/effect/dist/Deferred.js");
export const References = await load("node_modules/effect/dist/References.js");
export const Statement = await load("node_modules/effect/dist/sql/Statement.js");
export const SqlClient = await load("node_modules/effect/dist/sql/SqlClient.js");
export const TestClock = await load("node_modules/effect/dist/testing/TestClock.js");
export const Contracts = await load("node_modules/@t3tools/contracts/src/index.ts");

export const run = (effect) =>
  Effect.runPromise(effect.pipe(Effect.provideService(References.MinimumLogLevel, "Error")));
