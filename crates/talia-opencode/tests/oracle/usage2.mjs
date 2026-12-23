// Writes tests/fixtures/usage2.json: what upstream reads of the budgets of an
// OpenCode 2 server's Console workspace. Each case is a scripted server that
// upstream's own client asks; what it asked and what it made of the answer are
// recorded.
import * as fs from "node:fs";
import { createServer } from "node:http";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Fiber = await bare("effect/Fiber");
const Layer = await bare("effect/Layer");
const TestClock = await bare("effect/testing/TestClock");
const FetchHttpClient = await bare("effect/http/FetchHttpClient");
const Client = await load("packages/provider-opencode/src/server/v2/OpenCode2Client.ts");

const NOW = Date.UTC(2026, 0, 1);
const later = (hours) => NOW + hours * 3_600_000;

const meter = (percent, more = {}) => ({ percent, limited: false, resetsAt: later(1), ...more });
const go = {
  rolling: meter(12.5),
  weekly: meter(140, { resetsAt: later(100) + 0.75 }),
  monthly: meter(3, { limited: true, resetsAt: later(500) }),
};
const model = (providerID, modelID, name, spent) => ({
  providerID,
  modelID,
  name,
  ...(spent === undefined ? {} : { spent }),
});
const budget = (id, more = {}) => ({
  id,
  limit: 100,
  spent: 25,
  scope: "each",
  per: "set",
  coverage: "all",
  models: [],
  shared: false,
  resetsAt: later(24),
  ...more,
});
const two = [model("anthropic", "claude-parity", "Claude Parity"), model("openai", "gpt", "GPT")];
const spent = [model("anthropic", "claude-parity", "Claude Parity", 100), model("openai", "gpt", "GPT", 1)];
const workspace = (more = {}) => ({
  id: "wrk_1",
  name: "  Team  ",
  usageURL: "HTTPS://Opencode.Example:443/w/../usage",
  ...more,
});
const answer = (data, more = {}) => ({
  location: { directory: "/work" },
  data: data === null ? null : { workspace: workspace(), budgets: [], ...data },
  ...more,
});
const providers = {
  data: [
    { id: "anthropic", integrationID: "opencode" },
    { id: "opencode-go", integrationID: "opencode" },
    { id: "local" },
    { id: "openai", integrationID: "openai" },
    { id: "opencode", integrationID: "opencode" },
  ],
};

const json = (status, body) => ({ status, type: "application/json; charset=utf-8", body: JSON.stringify(body) });
const ok = (data, more) => json(200, answer(data, more));

const cases = [
  { name: "no such route", limits: { status: 404, type: "text/plain", body: "no" } },
  { name: "no such method", limits: { status: 405, type: "text/plain", body: "" } },
  { name: "the web app's page", limits: { status: 200, type: "text/html ; charset=utf-8", body: "<html>" } },
  { name: "another kind of page", limits: { status: 200, type: "Text/HTML", body: "<html>" } },
  { name: "a refusal that says why", limits: json(500, { message: "  Console login expired  " }) },
  { name: "a refusal that says nothing", limits: json(503, { message: "   " }) },
  { name: "a refusal that is no json", limits: { status: 502, type: "text/html", body: "<html>" } },
  { name: "a wrong password", limits: json(401, { _tag: "UnauthorizedError", message: "Unauthorized" }) },
  { name: "no workspace", limits: ok(null), directory: "/work/a b/é" },
  { name: "of a server somebody else runs", limits: ok(null), directory: undefined },
  { name: "a workspace with nothing to spend", limits: ok({}) },
  { name: "nothing to spend, no usable address", limits: ok({ workspace: workspace({ usageURL: "ftp://x/y" }) }) },
  { name: "an address that is none", limits: ok({ workspace: workspace({ usageURL: "usage" }), go }) },
  { name: "a workspace without a name", limits: ok({ workspace: workspace({ name: "   " }), go }) },
  { name: "the Go plan", limits: ok({ go }) },
  { name: "a budget for all spend", limits: ok({ budgets: [budget("b")] }), providers: json(200, providers) },
  { name: "providers that cannot be listed", limits: ok({ budgets: [budget("b")] }), providers: json(500, {}) },
  { name: "providers that do not read", limits: ok({ budgets: [budget("b")] }), providers: json(200, { data: [{}] }) },
  {
    name: "budgets of every kind",
    limits: ok({
      go,
      budgets: [
        budget("z-shared", { shared: true, spent: 250 }),
        budget("b-combined", { scope: "combined", spent: -3 }),
        budget("a-none", { limit: 0, coverage: "models", models: two }),
        budget("c-empty", { coverage: "models", limit: -1 }),
        budget("d-each", { per: "model", coverage: "models", models: spent, spent: 101, limit: 300 }),
        budget("e-some", { per: "model", coverage: "models", models: [spent[0], two[1]] }),
        budget("f-most", { per: "model", spent: 50 }),
        budget("g-named", { per: "model", coverage: "models", models: [] }),
        budget("H-case", { coverage: "models", models: [two[0]], spent: 33.333 }),
      ],
    }),
    providers: json(200, providers),
  },
  { name: "no location", limits: json(200, { data: null }) },
  { name: "no data", limits: json(200, { location: { directory: "/work" } }) },
  { name: "a name that is null", limits: ok({ workspace: workspace({ name: null }) }) },
  { name: "a plan that is null", limits: ok({ go: null }) },
  { name: "a time out of range", limits: ok({ budgets: [budget("b", { resetsAt: 9e15 })] }) },
  { name: "a scope nobody knows", limits: ok({ budgets: [budget("b", { scope: "all" })] }) },
  { name: "what is not known is left alone", limits: ok({ extra: true }, { more: 1 }) },
  { name: "not json", limits: { status: 200, type: "application/json", body: "{" } },
  { name: "no answer in time", limits: null },
  { name: "no providers in time", limits: ok({ budgets: [budget("b")] }), providers: null },
];

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const recorded = [];
for (const it of cases) {
  const requests = [];
  let waiting;
  const asked = new Promise((resolve) => (waiting = resolve));
  const server = createServer((request, response) => {
    requests.push(request.url);
    const what = request.url.startsWith("/api/provider") ? it.providers : it.limits;
    if (!what) return waiting();
    response.writeHead(what.status, { "content-type": what.type });
    response.end(what.body);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const directory = "directory" in it ? it.directory : "/work";
  const program = Effect.gen(function* () {
    const clients = yield* Client.make;
    const connection = yield* clients.connect({ baseUrl, password: "parity-password" });
    return yield* connection.usageLimits(directory);
  });
  const late = it.limits === null || it.providers === null;
  const driven = Effect.gen(function* () {
    yield* TestClock.setTime(NOW);
    const fiber = yield* Effect.forkChild(program);
    if (late) {
      yield* Effect.promise(() => asked.then(() => sleep(100)));
      yield* TestClock.adjust("5 seconds");
    }
    return yield* Fiber.join(fiber);
  });
  const limits = await Effect.runPromise(
    driven.pipe(Effect.provide(Layer.mergeAll(FetchHttpClient.layer, TestClock.layer())), Effect.scoped),
  );
  server.closeAllConnections();
  server.close();
  recorded.push({
    ...it,
    directory: directory ?? null,
    requests,
    // JSON has no `undefined`: a route the server lacks reads as `null`.
    limits: undefined,
    answers: { limits: it.limits, providers: it.providers ?? null },
    providers: undefined,
    read: limits === undefined ? null : JSON.parse(JSON.stringify(limits)),
  });
}

fs.writeFileSync(
  `${crate}tests/fixtures/usage2.json`,
  `${JSON.stringify({ now: NOW, cases: recorded }, null, 1)}\n`,
);
process.exit(0);
