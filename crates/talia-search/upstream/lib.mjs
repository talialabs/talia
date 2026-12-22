// Shared by the scripts here: imports upstream's code from the pinned checkout.
// Run them with upstream's Node after `. scripts/upstream-env.sh`.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");

const server = NodePath.join(upstream, "apps/server");
export const load = (path) => import(NodeURL.pathToFileURL(NodePath.join(server, path)).href);
export const shared = (name) =>
  import(NodeURL.pathToFileURL(NodePath.join(upstream, "packages/shared/src", name)).href);

// Upstream's code must never see the user's home.
export const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-search-fixtures-"));
process.env.HOME = home;

export const Effect = await load("node_modules/effect/dist/Effect.js");
export const Layer = await load("node_modules/effect/dist/Layer.js");
export const Schema = await load("node_modules/effect/dist/Schema.js");
export const DateTime = await load("node_modules/effect/dist/DateTime.js");
export const References = await load("node_modules/effect/dist/References.js");
export const SqlClient = await load("node_modules/effect/dist/sql/SqlClient.js");
export const TestClock = await load("node_modules/effect/dist/testing/TestClock.js");
export const Contracts = await load("node_modules/@t3tools/contracts/src/index.ts");

export const run = (effect) =>
  Effect.runPromise(effect.pipe(Effect.provideService(References.MinimumLogLevel, "Error")));

export const fixtureDirectory = NodePath.join(import.meta.dirname, "../tests/fixtures");

// One line per entry of a list, so that a change reads as one.
export const write = (name, value) => {
  const lines = (list) => `[\n${list.map((entry) => JSON.stringify(entry)).join(",\n")}\n]`;
  const text = `{\n${Object.entries(value)
    .map(([key, entry]) => {
      const body = Array.isArray(entry) ? lines(entry) : JSON.stringify(entry);
      return `${JSON.stringify(key)}:${body}`;
    })
    .join(",\n")}\n}\n`;
  NodeFS.mkdirSync(fixtureDirectory, { recursive: true });
  NodeFS.writeFileSync(NodePath.join(fixtureDirectory, name), text);
};

export const cleanUp = () => NodeFS.rmSync(home, { recursive: true, force: true });
