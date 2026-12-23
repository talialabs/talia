// Prints what upstream's `machineHasWork` says about the leases under this
// process's temporary folder, for the test that holds one as talia does.
//
//   TMPDIR=<folder> node crates/talia-maintenance/tests/upstream/read-lease.mjs
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const server = NodePath.join(upstream, "apps/server");
const require = NodeModule.createRequire(NodePath.join(server, "package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);

const Effect = await load(require.resolve("effect/Effect"));
const NodeServices = await load(require.resolve("@effect/platform-node/NodeServices"));
const Coordinator = await load(
  NodePath.join(server, "src/provider/providerMaintenanceCommandCoordinator.ts"),
);

const work = await Effect.runPromise(
  Coordinator.machineHasWork().pipe(Effect.provide(NodeServices.layer)),
);
console.log(work);
