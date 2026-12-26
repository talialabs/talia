// A whole deployment, rehearsed: alchemy runs as it will, builds the Worker and sends its orders, but
// the answers of Cloudflare are made up here, and nothing leaves this machine. It shows what is really
// sent (inspect.ts sees only what is declared): the way to the database, the names, and which addresses
// are used at all, which is what the token needs to be allowed. Not rehearsed: the database's tables
// (`test` does that with a real Postgres), and the store of the deployment's state, only that a plan
// does not make it.
//
//   run-in-copy rehearsal.ts [FILE]                    also writes what is deployed then into FILE
//   run-in-copy rehearsal.ts again FILE [NAME=VALUE]   what `deploy plan --detailed` says when that is
//                                                      there and one setting is another; changes nothing
import * as Assert from "node:assert/strict";
import * as FS from "node:fs";
import * as Net from "node:net";
import * as Zlib from "node:zlib";

import * as Alchemy from "alchemy";
import * as Apply from "alchemy/Apply";
import { formatPlanLines } from "alchemy/Cli/LoggingCli";
import { evalStack } from "alchemy/EvalStack";
import * as Plan from "alchemy/Plan";
import { inMemoryState } from "alchemy/State";
import { encodeState, reviveState } from "alchemy/State/StateEncoding";
import * as Effect from "effect/Effect";
import * as Logger from "effect/Logger";

import stack, { program } from "../alchemy.run.ts";
import { ACCOUNT, useMadeUpSettings } from "./madeUp.ts";

type Json = Record<string, any>;
const args = process.argv.slice(2);
const isAgain = args[0] === "again";
const file = isAgain ? args[1]! : args[0];
const before = isAgain ? (JSON.parse(FS.readFileSync(file!, "utf8"), reviveState) as Json) : {};
const changed = isAgain ? args.slice(2).map((arg) => /^(\w+)=(.*)$/su.exec(arg)!.slice(1)) : [];
useMadeUpSettings({ ...before["settings"], ...Object.fromEntries(changed) });
const settings = { ...process.env };
Net.Socket.prototype.connect = function () {
  throw new Error("the rehearsal wanted to reach something outside");
};

const ZONE = {
  id: "1".repeat(32),
  name: "example.test",
  status: "active",
  type: "full",
  account: { id: ACCOUNT },
};

const ZONES = [ZONE, { ...ZONE, id: "2".repeat(32), name: "machines.test" }];

/** Everything that was sent, without the ids: "PUT cloudflare /accounts/…/workers/domains". */
const calls = new Set<string>();
const unknown = new Set<string>();
const sent: Record<string, Array<Json>> = {};
const send = (kind: string, what: Json) => (sent[kind] ??= []).push(what);

let count = 0;
const newId = () => String((count += 1)).padStart(32, "0");
const queues: Array<Json> = before["queues"] ?? [];
const consumers: Array<Json> = before["consumers"] ?? [];
const hyperdrives: Array<Json> = before["hyperdrives"] ?? [];
let worker: Json | undefined = before["worker"];

const page = (items: ReadonlyArray<Json>) => ({ items });
const NOT_FOUND = Symbol("not found");
type Answer = Json | ReadonlyArray<Json> | typeof NOT_FOUND | undefined;

const cloudflare = async (method: string, path: string, request: Request): Promise<Answer> => {
  const body = async () => (await request.json()) as Json;
  const [, area, id, sub, subId] = path.split("/");
  if (path === "/zones" && method === "GET") {
    const name = new URL(request.url).searchParams.get("name");
    return page(ZONES.filter((zone) => zone.name === name));
  }
  if (area === "zones" && !sub && method === "GET") return ZONES.find((zone) => zone.id === id);
  if (area === "queues") {
    const queue = queues.find((entry) => entry["queue_id"] === id);
    if (!id && method === "GET") return page(queues);
    if (!id) {
      const { queue_name, settings } = await body();
      queues.push({ queue_id: newId(), queue_name, settings: { ...settings } });
      send("names", { queue: queue_name });
      return queues.at(-1);
    }
    if (!queue) return NOT_FOUND;
    if (!sub) {
      if (method === "PATCH") Object.assign(queue["settings"], (await body())["settings"]);
      return queue;
    }
    if (subId) {
      const consumer = consumers.find((entry) => entry["consumer_id"] === subId);
      if (method === "PUT") Object.assign(consumer!, await body());
      return consumer;
    }
    if (method === "GET") return page(consumers.filter((entry) => entry["queue_id"] === id));
    const asked = await body();
    consumers.push({ consumer_id: newId(), queue_id: id, script: asked["script_name"], ...asked });
    return consumers.at(-1);
  }
  if (area === "hyperdrive" && id === "configs") {
    if (sub) return hyperdrives.find((entry) => entry["id"] === sub);
    if (method === "GET") return page(hyperdrives);
    const { origin, ...rest } = await body();
    send("origins", origin);
    const { password: _, ...shown } = origin;
    hyperdrives.push({ id: newId(), ...rest, origin: shown });
    send("names", { hyperdrive: rest["name"] });
    send("hyperdrive", rest);
    return hyperdrives.at(-1);
  }
  if (area !== "workers") return undefined;
  if (id === "domains") {
    if (method === "GET") return [];
    const asked = await body();
    send("domains", asked);
    return { id: newId(), zone_name: ZONE.name, ...asked };
  }
  if (id === "durable_objects") return page([]);
  if (id !== "scripts") return undefined;
  if (!sub) return worker ? [worker] : [];
  if (subId === "schedules") return { schedules: method === "PUT" ? await request.json() : [] };
  if (!subId && method === "PUT") {
    const form = await request.formData();
    const metadata = JSON.parse(await new Response(form.get("metadata")!).text()) as Json;
    let bytes = 0;
    for (const [name, part] of form) {
      if (typeof part === "string" || name === "metadata" || name.endsWith(".map")) continue;
      const content = await part.bytes();
      // The database's address is Hyperdrive's alone.
      Assert.ok(
        !/made-up-p(?:@|%40)ss|made-up\.user/u.test(Buffer.from(content).toString("latin1")),
        name,
      );
      bytes += Zlib.gzipSync(content).length;
    }
    send("names", { worker: sub });
    send("workers", { ...metadata, bytes });
    worker = { id: sub, tag: newId(), etag: "made-up", handlers: ["fetch"], ...metadata };
    return worker;
  }
  if (!worker) return NOT_FOUND;
  if (subId === "subdomain") {
    if (method !== "GET") send("subdomains", await body());
    return { enabled: false, previews_enabled: false };
  }
  if (subId === "deployments") return { deployments: [] };
  if (subId === "settings") {
    const bindings = (worker["bindings"] as Array<Json>).map(({ text: _, ...binding }) => ({
      ...binding,
      ...(binding["type"] === "durable_object_namespace" ? { namespace_id: newId() } : {}),
    }));
    return { ...worker, bindings };
  }
  return undefined;
};

globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
  const request = new Request(input, init);
  const url = new URL(request.url);
  const isCloudflare = url.hostname === "api.cloudflare.com";
  const path = isCloudflare
    ? url.pathname.replace(/^\/client\/v4/u, "").replace(`/accounts/${ACCOUNT}`, "")
    : url.pathname;
  const call = `${request.method} ${url.hostname}${path.replaceAll(/\/(?:[0-9a-f]{32}|taliaconnect-[^/]+)/gu, "/…")}`;
  calls.add(call);
  const answer = isCloudflare ? await cloudflare(request.method, path, request) : undefined;
  if (answer === undefined) {
    if (!unknown.has(call)) console.error(`rehearsal: no answer is known for ${call}`);
    unknown.add(call);
  }
  if (answer === undefined || answer === NOT_FOUND) {
    const error = { code: path.includes("/scripts/") ? 10007 : "not_found", message: "Not Found" };
    return Response.json(isCloudflare ? { success: false, errors: [error] } : error, {
      status: 404,
    });
  }
  if (!isCloudflare) return Response.json(answer);
  const items = "items" in answer ? (answer["items"] as ReadonlyArray<Json>) : undefined;
  const all = { page: 1, per_page: 1_000, total_pages: 1 };
  return Response.json({
    ...{ success: true, errors: [], messages: [], result: items ?? answer },
    ...(items ? { result_info: { ...all, count: items.length, total_count: items.length } } : {}),
  });
}) as typeof globalThis.fetch;

// Alchemy asks again and again until a thing is ready, so a wrong answer would wait for ever.
setTimeout(() => {
  console.error(`rehearsal: not done after two minutes; asked so far:\n${[...calls].join("\n")}`);
  process.exit(1);
}, 120_000).unref();

const resources: Record<string, Record<string, Record<string, any>>> = before["resources"] ?? {};
const state = inMemoryState(resources);
const run = <A>(use: (plan: Plan.Plan) => Effect.Effect<A, unknown, any>) =>
  Effect.runPromise(
    evalStack(
      Alchemy.Stack(
        stack.stackName,
        { providers: stack.providers, state } as never,
        program as never,
      ) as never,
      (built: Alchemy.CompiledStack) => Effect.flatMap(Plan.make(built), use),
      { stage: "prod" },
    ).pipe(Effect.provide(Logger.layer([]))) as Effect.Effect<A>,
  );

if (isAgain) {
  const lines = await run((plan) => Effect.succeed(formatPlanLines(plan, { detailed: true })));
  console.log(lines.join("\n"));
  for (const call of calls) Assert.ok(call.startsWith("GET "), `a plan sent ${call}`);
  process.exit(0);
}

// `deploy plan` before there is a place for the state: with CI set, alchemy says so and makes nothing.
const planned = await Effect.runPromise(
  evalStack(stack as never, (built: Alchemy.CompiledStack) => Plan.make(built), {
    stage: "prod",
  }).pipe(Effect.provide(Logger.layer([]))) as Effect.Effect<unknown>,
).then(
  (): Json => ({ message: "a plan went through without a place for the state" }),
  (error: unknown) => error as Json,
);
Assert.deepEqual(planned["requires"]?.action, "bootstrap", String(planned["message"]));
for (const call of calls) Assert.ok(call.startsWith("GET "), `a plan sent ${call}`);
calls.clear();

const output = (await run((plan) => Apply.apply(plan))) as Json;
Assert.equal(output["url"], "https://relay.example.test");

for (const call of [...calls].sort()) console.log(call);
Assert.deepEqual([...unknown], [], "something was asked that this rehearsal does not know");
// Only the website's owner touches the zone; the Worker, not the deployment, makes DNS records.
for (const call of calls) {
  Assert.ok(!/\/zones/u.test(call) || call.startsWith("GET "), call);
  Assert.ok(!/dns_records|tokens|cfd_tunnel|\/r2\/|email/u.test(call), call);
}
Assert.deepEqual(sent["origins"], [
  {
    ...{ scheme: "postgres", host: "database.example.test", port: 5432, database: "postgres" },
    ...{ user: "made-up.user", password: "made-up-p@ss" },
  },
]);
Assert.deepEqual(sent["hyperdrive"]![0]!["caching"], { disabled: true });
Assert.equal(sent["hyperdrive"]![0]!["origin_connection_limit"], 5);
Assert.deepEqual(
  sent["domains"]!.map((domain) => [domain["hostname"], domain["zone_id"]]),
  [["relay.example.test", ZONE.id]],
);
for (const name of sent["names"]!.flatMap(Object.values)) {
  Assert.match(name, /^taliaconnect-/u);
  Assert.doesNotMatch(name, /t3-?(?:code|connect|relay)/u);
}
const [upload] = sent["workers"]!;
console.log(`the Worker has ${Math.round(upload!["bytes"] / 1_000)} kB, compressed`);
Assert.ok(upload!["bytes"] < 3_000_000, "more than Cloudflare's free plan takes");
Assert.deepEqual(upload!["placement"], { region: "aws:eu-central-1" });
for (const { type, name, text } of upload!["bindings"] as Array<Json>) {
  if (type === "plain_text") Assert.doesNotMatch(`${text}`, /made-up|PRIVATE KEY/u, name);
  // The database's password is Hyperdrive's alone.
  Assert.doesNotMatch(`${name} ${text}`, /DATABASE_URL|made-up-p/u);
}
// The key for phone notices is a secret of the Worker and stands nowhere else.
const pushKeys = (upload!["bindings"] as Array<Json>).filter(({ name }) => /PUSH_KEY/u.test(name));
Assert.deepEqual(
  pushKeys.map(({ type, name }) => [type, name]),
  [["secret_text", "CONNECT_PUSH_KEY"]],
);
Assert.equal(
  JSON.stringify(sent).split(process.env["CONNECT_PUSH_KEY"]!).length - 1,
  1,
  "the key for phone notices was sent more than once",
);
// T3's own push to phones, which reads the titles, stays off.
for (const { name } of upload!["bindings"] as Array<Json>) {
  Assert.doesNotMatch(name, /^(?:APNS_(?:TEAM|KEY|BUNDLE|PRIVATE)|FCM_SERVICE)/u);
}
// Which application is which: with the app's sign-in one gets into the machines, with the other not.
const applications = (upload!["bindings"] as Array<Json>)
  .filter(({ name }) => name.endsWith("_OAUTH_CLIENT_ID"))
  .map(({ name, text }) => [name, JSON.parse(text).value]);
Assert.deepEqual(Object.fromEntries(applications), {
  CLERK_CLI_OAUTH_CLIENT_ID: "made-up",
  CLERK_APP_OAUTH_CLIENT_ID: "made-up-app",
});

// The same settings once more change nothing.
const again = await run((plan) =>
  Effect.succeed(Object.entries(plan.resources).filter(([, node]) => node.action !== "noop")),
);
Assert.deepEqual(
  again.map(([name]) => name),
  [],
);
if (file) {
  const there = { settings, queues, consumers, hyperdrives, worker, resources };
  FS.writeFileSync(file, JSON.stringify(encodeState(there)));
}
console.log("the rehearsal went through");
process.exit(0);
