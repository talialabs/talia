// Lists what a deployment would order, and ends with an error when that is not what was agreed on:
// a database, a service that costs or that we do not use, a token made on the way, a DNS zone
// of its own, a name of T3's. It runs the deployment's own program (../alchemy.run.ts) with the
// settings in the environment and an empty state in memory, and asks nobody anything: no account is
// needed. `deploy` runs it first, and `test` with made-up settings.
//
//   run-in-copy inspect.ts                              with the settings of the environment
//   run-in-copy inspect.ts --made-up [NAME=value ...]   with made-up ones, and only these
import { isDeepStrictEqual } from "node:util";

import * as Alchemy from "alchemy";
import { evalStack } from "alchemy/EvalStack";
import { inMemoryState } from "alchemy/State";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";

import stack, { program } from "../alchemy.run.ts";
import { managedEndpointTunnelNamePrefix } from "../src/deploymentConfig.ts";
import { readWebPushKey } from "../src/webPush/WebPushSigner.ts";
import { useMadeUpSettings } from "./madeUp.ts";

/** Everything that is ordered: its kind, and how many of it. What is not here is refused. */
const AGREED: Record<string, number> = {
  "Cloudflare.Worker": 1,
  "Cloudflare.Hyperdrive": 1,
  // Phones have two queues each that stay empty: T3's program has no setting for them, and they are
  // free. The third pair removes tunnels.
  "Cloudflare.Queues.Queue": 6,
  "Cloudflare.Queues.Consumer": 3,
  // These two are only entries of the deployment's state.
  "Alchemy.KeyPair": 1,
  "Alchemy.Random": 1,
};

const STAGE = "prod";

const [madeUp, ...changed] = process.argv.slice(2);
if (madeUp === "--made-up") {
  useMadeUpSettings(Object.fromEntries(changed.map((setting) => setting.split(/=(.*)/su))));
}

const { resources, actions } = await Effect.runPromise(
  // The deployment's own state is at Cloudflare; everything else is as it will be.
  evalStack(
    Alchemy.Stack(
      stack.stackName,
      { providers: stack.providers, state: inMemoryState() } as never,
      program as never,
    ) as never,
    (built: Alchemy.CompiledStack) => Effect.succeed(built),
    { stage: STAGE },
  ) as Effect.Effect<Alchemy.CompiledStack>,
).catch((error: unknown) => {
  // A missing or wrong setting; the text names it.
  console.error(`inspect: ${error instanceof Error ? error.message : String(error)}`);
  process.exit(1);
});

const problems: Array<string> = [];
const found = new Map<string, Array<string>>();
for (const [name, resource] of Object.entries(resources)) {
  found.set(resource.Type, [...(found.get(resource.Type) ?? []), name]);
}
for (const [kind, names] of found) {
  console.log(`${kind}: ${names.join(", ")}`);
  if (names.length !== (AGREED[kind] ?? 0)) {
    problems.push(`${names.length} of ${kind} ordered, agreed were ${AGREED[kind] ?? 0}`);
  }
}
for (const kind of Object.keys(AGREED)) {
  if (!found.has(kind)) problems.push(`${kind} is missing`);
}
if (Object.keys(actions).length > 0) problems.push(`actions: ${Object.keys(actions).join(", ")}`);

for (const resource of Object.values(resources)) {
  if (resource.Type === "Cloudflare.Hyperdrive") {
    const { caching, originConnectionLimit } = resource.Props as Record<string, unknown>;
    console.log(`the way to the database: ${JSON.stringify({ caching, originConnectionLimit })}`);
    if (!isDeepStrictEqual(caching, { disabled: true })) {
      problems.push(
        "Hyperdrive must not keep answers: somebody who was taken out could still get in",
      );
    }
  }
  if (resource.Type === "Cloudflare.Worker") {
    const { domain, placement, workersDev } = resource.Props as Record<string, unknown>;
    console.log(`the service: ${JSON.stringify({ domain, placement, workersDev })}`);
    if (workersDev !== false) problems.push("the service must not answer under workers.dev");
  }
}
const names = [stack.stackName, managedEndpointTunnelNamePrefix(STAGE), ...Object.keys(resources)];
for (const name of names) if (/t3/iu.test(name)) problems.push(`a name of T3's: ${name}`);

// The service would run with a wrong key and only refuse phone notices, so it is looked at here.
const pushKey = process.env["CONNECT_PUSH_KEY"] ?? "";
if (pushKey === "") {
  console.log("phone notices: there is no key, so no machine can send any");
} else {
  const key = readWebPushKey(Redacted.make(pushKey));
  if (key === null) problems.push("CONNECT_PUSH_KEY is not a P-256 key in PKCS #8, in base64");
  // Everybody may know it. When it is another one than last time, every phone subscribes anew.
  else console.log(`phone notices: the public key is ${key.publicKey}`);
}

for (const problem of problems) console.error(`inspect: ${problem}`);
process.exit(problems.length > 0 ? 1 : 0);
