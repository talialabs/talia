// What the recorders share: upstream's modules, imported from the checkout
// without writing to it.

import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const here = NodePath.dirname(fileURLToPath(import.meta.url));
export const upstream = process.env.TALIA_UPSTREAM;
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));

export const pkg = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);
export const file = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);

export const writeExpected = (name, value) => {
  const directory = NodePath.join(here, "expected");
  NodeFS.mkdirSync(directory, { recursive: true });
  NodeFS.writeFileSync(NodePath.join(directory, `${name}.json`), `${JSON.stringify(value, null, 1)}\n`);
};
