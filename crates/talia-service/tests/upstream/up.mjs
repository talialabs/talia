// What upstream's `t3 up` starts from, by what is set up and which flags are given:
//   . scripts/upstream-env.sh && node crates/talia-service/tests/upstream/up.mjs
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = process.env.TALIA_UPSTREAM;
const require = createRequire(join(root, "apps/server/package.json"));
const Option = await import(pathToFileURL(require.resolve("effect/Option")).href);
const { planRoutes } = await import(join(root, "apps/server/src/cli/up.ts"));

const cases = [];
const flag = [null, true, false];
for (const installed of [true, false])
  for (const on of flag)
    for (const lan of [true, false])
      for (const connectFlag of flag)
        for (const lanFlag of flag) {
          const { routes, ask } = planRoutes(
            { installed, connect: on, lan },
            { connect: Option.fromNullishOr(connectFlag), lan: Option.fromNullishOr(lanFlag) },
          );
          cases.push({
            installed, on, lan, flags: [connectFlag, lanFlag],
            connect: routes.connect, opens: routes.lan, asks: ask.length > 0,
          });
        }
const lines = cases.map((one) => `  ${JSON.stringify(one)}`).join(",\n");
writeFileSync(join(import.meta.dirname, "up.json"), `[\n${lines}\n]\n`);
