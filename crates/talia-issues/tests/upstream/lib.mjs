// What the recorders share. Upstream's modules are imported through the
// recorders of the pull requests, which write nothing into the checkout.

import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

export { file, pkg, upstream } from "../../../talia-pull-requests/tests/upstream/lib.mjs";

export const here = NodePath.dirname(fileURLToPath(import.meta.url));

export const writeExpected = (name, value) => {
  const directory = NodePath.join(here, "expected");
  NodeFS.mkdirSync(directory, { recursive: true });
  NodeFS.writeFileSync(NodePath.join(directory, `${name}.json`), `${JSON.stringify(value, null, 1)}\n`);
};
