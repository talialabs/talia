// A whole deployment, rehearsed: alchemy runs as it will, builds the Worker and sends its orders, but
// the answers of Cloudflare and PlanetScale are made up here, and nothing leaves this machine. It
// shows what is really sent (inspect.ts sees only what is declared): the size of the database in
// PlanetScale's own words, the names, and which addresses of the two are used at all, which is what
// the tokens need to be allowed. Not rehearsed: the database's migrations, and the store of the
// deployment's state, only that a plan does not make it.
import * as Assert from "node:assert/strict";
import * as Net from "node:net";
import * as Zlib from "node:zlib";

import * as Alchemy from "alchemy";
import * as Apply from "alchemy/Apply";
import { evalStack } from "alchemy/EvalStack";
import * as Plan from "alchemy/Plan";
import { inMemoryState } from "alchemy/State";
import * as Effect from "effect/Effect";
import * as Logger from "effect/Logger";

import stack, { program } from "../alchemy.run.ts";
import { ACCOUNT, useMadeUpSettings } from "./madeUp.ts";

useMadeUpSettings();
Net.Socket.prototype.connect = function () {
  throw new Error("the rehearsal wanted to reach something outside");
};

type Json = Record<string, any>;
const NOW = "2026-01-01T00:00:00Z";
const ZONE = {
  id: "1".repeat(32),
  name: "example.test",
  status: "active",
  type: "full",
  account: { id: ACCOUNT },
};

/** Everything that was sent, without the ids: "PUT cloudflare /accounts/…/workers/domains". */
const calls = new Set<string>();
const unknown = new Set<string>();
const sent: Record<string, Array<Json>> = {};
const send = (kind: string, what: Json) => (sent[kind] ??= []).push(what);

let count = 0;
const newId = () => String((count += 1)).padStart(32, "0");
const queues: Array<Json> = [];
const consumers: Array<Json> = [];
const hyperdrives: Array<Json> = [];
let worker: Json | undefined;
let database: Json | undefined;

const page = (items: ReadonlyArray<Json>) => ({ items });
const NOT_FOUND = Symbol("not found");
type Answer = Json | ReadonlyArray<Json> | typeof NOT_FOUND | undefined;

const cloudflare = async (method: string, path: string, request: Request): Promise<Answer> => {
  const body = async () => (await request.json()) as Json;
  const [, area, id, sub, subId] = path.split("/");
  if (path === "/zones" && method === "GET") {
    return new URL(request.url).searchParams.get("name") === ZONE.name ? page([ZONE]) : page([]);
  }
  if (path === `/zones/${ZONE.id}` && method === "GET") return ZONE;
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
      bytes += Zlib.gzipSync(await part.bytes()).length;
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

const planetscale = async (method: string, path: string, request: Request): Promise<Answer> => {
  const at = `/v1/organizations/${process.env["PLANETSCALE_ORGANIZATION"]}/databases`;
  const region = { slug: "eu-central", provider: "AWS" };
  if (path === at && method === "POST") {
    const asked = (await request.json()) as Json;
    send("databases", asked);
    database = {
      id: newId(),
      state: "ready",
      ready: true,
      default_branch: "main",
      html_url: "",
      ...asked,
      region,
    };
    return database;
  }
  if (!path.startsWith(`${at}/`)) return undefined;
  if (!database) return NOT_FOUND;
  if (path === `${at}/${database["name"]}`) return database;
  const branch = {
    ...{ id: newId(), name: "main", state: "ready", ready: true, production: true, region },
    ...{
      kind: "postgresql",
      cluster_architecture: "x86_64",
      cluster_name: database["cluster_size"],
    },
    ...{ html_url: "", created_at: NOW, updated_at: NOW },
  };
  if (path === `${at}/${database["name"]}/branches/main`) return branch;
  if (path === `${at}/${database["name"]}/branches/main/roles` && method === "POST") {
    const asked = (await request.json()) as Json;
    send("names", { role: asked["name"] });
    return {
      ...{ id: newId(), access_host_url: "database.example.test", username: "made-up" },
      ...{ password: "made-up", database_name: "postgres", inherited_roles: [], ...asked, branch },
      ...{ created_at: NOW, updated_at: NOW, deleted_at: null, expires_at: null },
    };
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
  const answer = isCloudflare
    ? await cloudflare(request.method, path, request)
    : url.hostname === "api.planetscale.com"
      ? await planetscale(request.method, path, request)
      : undefined;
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

// Alchemy asks again and again until the database is ready, so a wrong answer would wait for ever.
setTimeout(() => {
  console.error(`rehearsal: not done after two minutes; asked so far:\n${[...calls].join("\n")}`);
  process.exit(1);
}, 120_000).unref();

const state = inMemoryState();
const run = <A>(use: (plan: Plan.Plan) => Effect.Effect<A, unknown, any>) =>
  Effect.runPromise(
    evalStack(
      Alchemy.Stack(
        stack.stackName,
        { providers: stack.providers, state } as never,
        program as never,
      ) as never,
      (built: Alchemy.CompiledStack) => {
        // There is no database that could be migrated.
        delete (built.resources["RelayPostgresDatabase"]!.Props as Json)["migrations"];
        return Effect.flatMap(Plan.make(built), use);
      },
      { stage: "prod" },
    ).pipe(Effect.provide(Logger.layer([]))) as Effect.Effect<A>,
  );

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
Assert.deepEqual(sent["databases"], [
  {
    ...{ name: "talia-connect", region: "eu-central", kind: "postgresql" },
    ...{ cluster_size: "PS_5_AWS_X86", replicas: 0 },
  },
]);
Assert.equal(sent["hyperdrive"]![0]!["origin_connection_limit"], 10);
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
}

// The same settings once more change nothing.
const again = await run((plan) =>
  Effect.succeed(Object.entries(plan.resources).filter(([, node]) => node.action !== "noop")),
);
Assert.deepEqual(
  again.map(([name]) => name),
  [],
);
console.log("the rehearsal went through");
process.exit(0);
