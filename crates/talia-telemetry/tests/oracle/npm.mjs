// What upstream's `NpmRelease` answers with a scripted `npm`, and without one
// with a stood-in registry: nothing goes over the network. Run through
// regenerate.sh, which feeds it to Node in upstream's server package; the
// argument is the file to write.
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Contracts from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { HttpClient, HttpClientResponse } from "effect/http";

const Npm = await import(`${process.cwd()}/src/cloud/npmRelease.ts`);
const Runner = await import(`${process.cwd()}/src/processRunner.ts`);

// What `npm view` prints and how it ends, by release.
const answers = {
  latest: [`{"version":"1.2.3","t3code":{"databaseMigration":7}}`, 0],
  nightly: [`"1.2.4-nightly.20261222.1"`, 0],
  "1.0.0": [`[{"version":"1.0.0","t3code":{"databaseMigration":2.5}}]`, 0],
  "2.0.0": [`{"version":"9.9.9"}`, 0],
  "3.0.0": [`{"error":{"code":"E404","summary":"No match"}}`, 1],
  "4.0.0": [`{"error":{"code":"E401"}}`, 1],
  "5.0.0": [`<html>`, 0],
  "6.0.0": [`[{"version":"6.0.0"},{"version":"6.0.0"}]`, 0],
};
const script = [
  "#!/bin/sh",
  'echo "$@" >> "$0.asked"',
  'case "$4" in',
  ...Object.entries(answers).map(
    ([spec, [printed, code]]) => `  t3@${spec}) printf '%s\\n' '${printed}'; exit ${code} ;;`,
  ),
  "esac",
  "",
].join("\n");

const registry = {
  latest: [200, `{"name":"t3","version":"2.0.0","t3code":{"databaseMigration":9}}`],
  nightly: [200, `{"name":"t3","version":"2.0.1-nightly.1"}`],
  "1.0.0": [404, `"version not found: 1.0.0"`],
  "2.0.0": [500, "broken"],
  "3.0.0": [200, "<html>"],
  "4.0.0": [301, ""],
};

const folder = mkdtempSync(join(tmpdir(), "npm-"));
const npm = join(folder, "npm");
writeFileSync(npm, script);
chmodSync(npm, 0o755);

const asked = [];
const http = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request, url) => {
    asked.push(url.href);
    const [status, body] = registry[url.pathname.split("/").at(-1)];
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(body || null, { status })));
  }),
);
const layer = Layer.effect(Npm.NpmRelease, Npm.make()).pipe(
  Layer.provide(Runner.layer),
  Layer.provide(http),
  Layer.provideMerge(NodeServices.layer),
);

const run = async (spec) => {
  const answer = await Effect.runPromise(
    Effect.flatMap(Npm.NpmRelease, (releases) => releases.get({ spec })).pipe(
      Effect.map((release) => ({
        success: Schema.encodeUnknownSync(
          Schema.toCodecJson(Schema.NullOr(Contracts.ServerNpmRelease)),
        )(release),
      })),
      Effect.catch((error) =>
        Effect.succeed({
          failure: Schema.encodeUnknownSync(Schema.toCodecJson(Contracts.ServerNpmReleaseError))(error),
        }),
      ),
      Effect.provide(layer),
    ),
  );
  return { spec, ...answer };
};

process.env.PATH = `${folder}:/usr/bin:/bin`;
const withNpm = [];
for (const spec of Object.keys(answers)) withNpm.push(await run(spec));
const argv = readFileSync(`${npm}.asked`, "utf8").trim().split("\n")[0];

process.env.PATH = join(folder, "empty");
const without = [];
for (const spec of Object.keys(registry)) without.push(await run(spec));
rmSync(folder, { recursive: true, force: true });

writeFileSync(
  process.argv[2],
  `${JSON.stringify({ script, argv, withNpm, without, asked }, null, 1)}\n`,
);
