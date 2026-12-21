// Imports upstream's code from the pinned checkout. Run the scripts here with
// upstream's Node after `. scripts/upstream-env.sh`.
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");

const server = NodePath.join(upstream, "apps/server");
export const load = (path) => import(NodeURL.pathToFileURL(NodePath.join(server, path)).href);
