// Upstream's own modules of the Muse provider, under Node.
import { pathToFileURL } from "node:url";

const root = process.env.TALIA_UPSTREAM;
if (!root) throw new Error("source scripts/upstream-env.sh first");

export const load = (path) => import(pathToFileURL(`${root}/packages/${path}`).href);
export const muse = (name) => load(`provider-muse/src/server/${name}`);
