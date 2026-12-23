// Runs cases.json with upstream's own refreshPathFromLoginShell (os-jank.ts)
// and writes down the PATH after every read. record.sh feeds this file to Node
// on stdin from upstream's server package.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Logger from "effect/Logger";

import { refreshPathFromLoginShell } from "./src/os-jank.ts";

const [here, out, tmp] = process.argv.slice(2);
const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "cases.json"), "utf8"));
const shell = NodePath.join(tmp, "bash");

const expected = {};
for (const { name, inherited, shells } of cases) {
  process.env.PATH = inherited;
  process.env.SHELL = shell;
  delete process.env.FNM_MULTISHELL_PATH;
  const paths = [];
  for (const body of shells) {
    NodeFS.writeFileSync(shell, `#!/bin/sh\n${body}\nexec /bin/sh -c "$2"\n`, { mode: 0o755 });
    await Effect.runPromise(
      refreshPathFromLoginShell().pipe(
        Effect.provideService(HostProcess.Platform, "linux"),
        Effect.provide(Logger.layer([])),
        Effect.provide(NodeServices.layer),
      ),
    );
    paths.push(process.env.PATH);
  }
  expected[name] = paths;
}
NodeFS.writeFileSync(out, `${JSON.stringify(expected, null, 2)}\n`);
