// What the recorders here share: the redesign's sources are read and the parts
// under test are run as they stand, with `effect` from the pinned checkout.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const tree = process.env.TALIA_REDESIGN ?? NodePath.join(NodeOS.homedir(), "code/t3code-base");

export const source = (file) => NodeFS.readFileSync(NodePath.join(tree, "apps/server/src", file), "utf8");

export function between(text, from, to) {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`${from} has moved`);
  return text.slice(start, end);
}

export const effect = (name) => {
  const require = createRequire(NodePath.join(process.env.TALIA_UPSTREAM, "apps/server/package.json"));
  return import(pathToFileURL(require.resolve(name)).href);
};
