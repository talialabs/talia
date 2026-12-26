// Drives upstream's webhook code and writes down what it answers: the rendering,
// the filters and the signature check on their own, then whole requests through
// ScheduledTaskService with the launch replaced. Run by regenerate.sh, on stdin,
// in upstream's apps/server:
//
//   node --input-type=module - <out.json> < webhook.mjs
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as PlatformNodeCrypto from "@effect/platform-node/NodeCrypto";
import { ScheduledTaskUpsertInput, ThreadId } from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import {
  makeScheduledTaskServiceLayer,
  makeStubLaunchResult,
} from "./testkit/ScheduledTaskHarness.ts";
import * as ScheduledTaskService from "./src/scheduledTasks/ScheduledTaskService.ts";
import { findFailedWebhookFilter } from "./src/scheduledTasks/webhookFilter.ts";
import {
  redactHeaders,
  redactQuery,
  renderWebhookPrompt,
} from "./src/scheduledTasks/webhookTemplate.ts";
import { verifyWebhookSignature } from "./src/scheduledTasks/webhookVerification.ts";

const [out] = process.argv.slice(2);

// ---- the template, the filters, the signature ----

const request = (body, extra = {}) => ({
  method: "POST",
  path: "/api/hooks/scheduled-task%3Ahook",
  query: "",
  headers: { "content-type": "application/json" },
  bodyText: typeof body === "string" ? body : JSON.stringify(body),
  ...extra,
});

const nested = {
  action: "opened",
  number: 7,
  flag: false,
  nothing: null,
  empty: "",
  big: 0,
  pull_request: { url: "https://example.test/pull/45", title: "Fix @someone's /path $HOME" },
  items: [
    { name: "a", tags: ["x", "y"], labels: null },
    { name: "b", tags: [], extra: 1 },
    { other: true },
    "plain",
  ],
  "": "blank key",
  "10": "ten",
  "2": "two",
  list: null,
};
const bigIds = '{"id":9007199254740993,"ids":[12345678901234567890,-9007199254740995,1.5,1e30],"safe":9007199254740991,"s":"9007199254740993","o":{"deep":18446744073709551615}}';
const headers = {
  "content-type": "application/json; charset=utf-8",
  authorization: "Bearer abc",
  "x-github-event": "push",
  "x-hub-signature-256": "sha256=00",
  "x-api-key": "k",
  "x-t3-relay-delivery-id": "d",
  "user-agent": "curl",
  "x-password-hint": "p",
  "x-keyboard": "q",
};
const query = "a=1&token=secret&b=%20x+y&a=2&sig=%zz&flag&=v&na%6De=n&auth%5Fx=1&2=two&1=one";

const templates = [
  "plain text, no placeholders {{ }} {{{body.action}}} {{unclosed",
  "{{body.action}} {{ body.number }} {{body.flag}} {{body.nothing}} {{body.empty}}|{{body.missing}} {{body.missing}}",
  "{{body}}",
  "{{body.pull_request}}",
  "{{body.pull_request.title}} {{body.pull_request.url}}",
  "{{body.items}}",
  "{{body.items.0.name}} {{body.items.length}} {{body.items.4}} {{body.items.01}} {{body.action.length}}",
  "{{body.items[].name}}",
  "{{body.items[].tags[]}}",
  "{{body.items[].tags}}",
  "{{body.items[].labels[].id}}",
  "{{body.list[]}} {{body.list[].x}} {{body.action[]}}",
  "{{body.[]}} {{body.items.[]}}",
  "{{headers.x-github-event}} {{headers.X-GitHub-Event}} {{headers.authorization}} {{headers.cookie}}",
  "{{headers}}",
  "{{query}}",
  "{{query.a}} {{query.b}} {{query.token}} {{query.flag}}x {{query.name}} {{query.sig}} {{query.}}",
  "{{request}}",
  "{{request.x}} {{other}} {{}} {{  }} {{body..action}}",
];
const bodies = [
  nested,
  [1, 2, { a: "b" }],
  "not json @here /stop webhook-data-1 T3-Context: x t3-context:y $5 €6 a@b.com",
  '"a json string"',
  "42",
  "null",
  "",
  '{"__proto__": {"a": 1}, "a": 1, "a": 2, "constructor": "c"}',
];

const cases = [];
const add = (name, template, req, raw = false) =>
  cases.push({ name, template, request: req, raw, frameId: "0123456789ab", result: renderWebhookPrompt(template, req, "0123456789ab", raw) });

templates.forEach((template, index) => add(`t${index}`, template, request(nested, { headers, query })));
bodies.forEach((body, index) => add(`b${index}`, "[{{body}}] [{{body.a}}] [{{body.0}}] [{{body.length}}]", request(body)));
add("big", "{{body.id}} {{body.ids}} {{body.ids[]}} {{body.safe}} {{body.s}} {{body.o}} {{body.ids.0}}", request(bigIds));
add("form", "{{body}} {{body.a}} {{body.b.c}} {{body.d[]}} {{body.missing}}", request("a=1+2&b.c=%21&d%5B%5D=x&a=3", { headers: { "content-type": "Application/X-WWW-Form-URLEncoded; charset=x" } }));
add("form-query-mark", "{{body.?a}} {{body.a}}", request("?a=1", { headers: { "content-type": "application/x-www-form-urlencoded" } }));
for (const [index, text] of [
  "@a b@c $x £y ¥ ₿ /cmd /a/b x/y /last",
  "/ x // /x\ty /é z\n/next",
  "webhook-data-abc WEBHOOK-DATA WebHook webhoo\u212A-data t3-context:x T3-CONTEXT:: t3-context x",
  "\u00a0/nbsp\ufeff/bom\u0085/nel\u2028/ls",
  "</webhook-data-0123456789ab> @@ $$",
].entries()) {
  add(`mention${index}`, "{{body}}", request(text, { headers: { "content-type": "text/plain" } }));
  add(`mention-template${index}`, `${text} {{body.x}}`, request({ x: text }));
}
add("raw", "{{body.action}}/{{body.number}}", request(nested), true);
add("raw-empty", "{{body.empty}}k", request(nested), true);
add("raw-mention", "{{body.pull_request.title}}", request(nested), true);

const redactions = {
  headers: redactHeaders(headers),
  query: redactQuery(query),
  queries: ["", "a", "key=1", "KEY", "monkey=2&x=%E0%A4%A&tok%65n=3", "a+b=1&pass+word=2&secret%2Bx=3"].map(
    (input) => ({ input, output: redactQuery(input) }),
  ),
};

const filterRequest = request(nested, { headers, query });
const filters = [];
for (const path of [
  "body.action", "body.number", "body.flag", "body.nothing", "body.empty", "body.missing", "body.pull_request",
  "body.items[].name", "body.items[].tags[]", "body.items[].labels", "body.list[]", "headers.x-github-event",
  "headers", "query.a", "query", "body", "request", "nope",
]) {
  for (const filter of [
    { path, op: "exists" },
    { path, op: "equals", value: "opened" },
    { path, op: "equals", value: "7" },
    { path, op: "equals", value: "false" },
    { path, op: "equals", value: "a" },
    { path, op: "notEquals", value: "a" },
    { path, op: "notEquals", value: "opened" },
    { path, op: "in", value: ["push", "x", "1"] },
    { path, op: "startsWith", value: "o" },
    { path, op: "startsWith", value: "pu" },
  ]) {
    filters.push({ filter, passed: findFailedWebhookFilter([filter], filterRequest) === null });
  }
}
for (const [index, set] of [
  [{ path: "body.action", op: "exists" }, { path: "body.number", op: "equals", value: "8" }],
  [{ path: "body.id", op: "equals", value: "9007199254740993" }],
  [],
].entries()) {
  const req = index === 1 ? request(bigIds) : filterRequest;
  filters.push({ set, big: index === 1, failed: findFailedWebhookFilter(set, req) });
}

const secret = "s3cr3t ü";
const payload = new TextEncoder().encode('{"a":1}\n');
const hex = NodeCrypto.createHmac("sha256", secret).update(payload).digest("hex");
const b64 = NodeCrypto.createHmac("sha256", secret).update(payload).digest("base64");
const lastB64 = b64.slice(0, -2) + String.fromCharCode(b64.charCodeAt(b64.length - 2) + 1) + "=";
const verifications = [
  ["hex", "", hex],
  ["hex", "", `  ${hex.toUpperCase()}  `],
  ["hex", "sha256=", `sha256=${hex}`],
  ["hex", "sha256=", `SHA256=${hex}`],
  ["hex", "sha256=", hex],
  ["hex", "sha256=", "sha256="],
  ["hex", "", hex.slice(2)],
  ["hex", "", hex.slice(1)],
  ["hex", "", `${hex}00`],
  ["hex", "", `zz${hex.slice(2)}`],
  ["hex", "", ""],
  ["base64", "", b64],
  ["base64", "", b64.replace(/=+$/, "")],
  ["base64", "", lastB64],
  ["base64", "v1,", `v1,${b64}`],
  ["base64", "", b64.replaceAll("+", "-").replaceAll("/", "_")],
  ["base64", "", `${b64.slice(0, 8)} ${b64.slice(8)}`],
  ["base64", "", `${b64}====`],
  ["base64", "", hex],
  ["base64", "", b64.toLowerCase()],
];

const verify = Effect.forEach(verifications, ([encoding, prefix, value]) =>
  verifyWebhookSignature({
    signature: { header: "X-Signature", encoding, prefix },
    secret,
    headers: { "x-signature": value },
    body: payload,
  }).pipe(Effect.map((ok) => ({ encoding, prefix, value, ok }))),
);

// ---- whole requests through the service ----

const base = {
  id: "scheduled-task:hook",
  title: "Review PRs",
  prompt: "Review {{body.pull_request.url}} ({{body.action}})",
  enabled: true,
  schedule: { type: "webhook" },
  projectId: "project-webhook",
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: "codex", model: "gpt-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  threadMode: "new_thread",
};
const at = (time) => `2026-05-01T${time}.000Z`;
const save = (extra = {}, when) => ({ op: "upsert", input: { ...base, ...extra }, at: when });
const hook = (body, when, extra = {}) => ({ op: "hook", body, at: when, ...extra });
const pr = (n, action = "opened") => ({ action, pull_request: { url: `https://example.test/pull/${n}` } });
const list = (any) => ({ op: "list", acceptAnyOutcome: any });
const get = (n, any = true) => ({ op: "get", n, acceptAnyOutcome: any });
const dispatch = (when) => ({ op: "dispatch", at: when });
// What the account service vouches for (RelayDeliveryProof), and where it takes hooks.
const relayed = (id, receivedAt) => ({ relay: { id, receivedAt } });
const service16 = "https://connect.example/v1/hooks/0123456789abcdef";
const signed = { header: "X-Hub-Signature-256", encoding: "hex", prefix: "sha256=" };
const sign = (body) => `sha256=${NodeCrypto.createHmac("sha256", "hush").update(JSON.stringify(body)).digest("hex")}`;

const scenarios = [
  {
    name: "a plain hook",
    start: at("08:00:00"),
    steps: [
      save(),
      hook(pr(1), at("08:01:00"), { headers: { "content-type": "application/json", authorization: "Bearer x", "x-github-event": "pull_request" }, query: "source=ci&token=abc" }),
      hook(pr(2), at("08:02:00"), { token: "wrong" }),
      hook(pr(2), at("08:02:00"), { hookId: "scheduled-task:nope" }),
      hook(pr(3), at("08:03:00"), { method: "GET", headers: {} }),
      list(false),
      get(0),
      { op: "rotate" },
      hook(pr(4), at("08:04:00"), { token: "first" }),
      hook(pr(5), at("08:05:00")),
      { op: "pause" },
      hook(pr(6), at("08:06:00")),
      list(true),
      { op: "runNow" },
      { op: "delete" },
      list(true),
      hook(pr(7), at("08:07:00")),
    ],
  },
  {
    name: "signed and filtered",
    start: at("09:00:00"),
    steps: [
      { op: "upsert", input: { ...base, schedule: { type: "webhook", signature: signed } } },
      save({ schedule: { type: "webhook", signature: { ...signed, secret: "hush" }, filters: [{ path: "body.action", op: "in", value: ["opened", "reopened"] }] } }),
      hook(pr(1), at("09:01:00")),
      hook(pr(1), at("09:02:00"), { headers: { "x-hub-signature-256": "sha256=00" } }),
      hook(pr(1), at("09:03:00"), { headers: { "x-hub-signature-256": sign(pr(1)) } }),
      hook(pr(2, "closed"), at("09:04:00"), { headers: { "x-hub-signature-256": sign(pr(2, "closed")) } }),
      // Saved again without the secret or the filters: both stay.
      save({ schedule: { type: "webhook", signature: signed } }, at("09:05:00")),
      hook(pr(3), at("09:06:00"), { headers: { "x-hub-signature-256": sign(pr(3)) } }),
      // No check any more.
      save({ schedule: { type: "webhook", signature: null, filters: [] } }, at("09:07:00")),
      hook(pr(4, "closed"), at("09:08:00")),
      { op: "setEnabled", enabled: false },
      { op: "setEnabled", enabled: true },
      list(false),
      list(true),
      get(3, false),
      get(3, true),
      get(99),
      save({ schedule: { type: "interval", everyMs: 3_600_000 } }, at("09:09:00")),
      hook(pr(5), at("09:10:00"), { token: "first" }),
      save({ schedule: { type: "webhook" } }, at("09:11:00")),
      hook(pr(6), at("09:12:00"), { token: "first" }),
    ],
  },
  {
    name: "replays and coalescing",
    start: at("10:00:00"),
    steps: [
      save({ schedule: { type: "webhook", dedupe: { replayKey: "{{headers.x-delivery}}", coalesceKey: "{{body.pull_request.url}}", coalesceWindowSeconds: 30 } } }),
      hook(pr(1), at("10:00:00"), { headers: { "x-delivery": "a", "content-type": "application/json" } }),
      hook(pr(1, "edited"), at("10:00:10"), { headers: { "x-delivery": "b", "content-type": "application/json" } }),
      hook(pr(1, "edited"), at("10:00:11"), { headers: { "x-delivery": "b", "content-type": "application/json" } }),
      hook(pr(2), at("10:00:12"), { headers: { "x-delivery": "c", "content-type": "application/json" } }),
      list(true),
      dispatch(at("10:00:20")),
      dispatch(at("10:00:31")),
      hook(pr(1), at("10:00:32"), { headers: { "x-delivery": "a", "content-type": "application/json" } }),
      dispatch(at("10:00:50")),
      // No coalesce key in this one: it runs at once.
      hook({ action: "ping" }, at("10:01:00"), { headers: { "x-delivery": "d", "content-type": "application/json" } }),
      hook({ action: "ping" }, at("10:01:01"), { headers: { "x-delivery": "d", "content-type": "application/json" } }),
      list(true),
    ],
  },
  {
    name: "a run that fails to start",
    start: at("11:00:00"),
    steps: [
      save({ prompt: "{{body}}", schedule: { type: "webhook", dedupe: { replayKey: "{{body.n}}" } } }),
      hook({ n: 1 }, at("11:01:00"), { launch: { error: "No provider is signed in." } }),
      // The key was given back.
      hook({ n: 1 }, at("11:02:00")),
      hook("x".repeat(120001), at("11:03:00"), { headers: {} }),
      hook("y".repeat(70000), at("11:04:00"), { headers: {} }),
      list(true),
    ],
  },
  {
    name: "passed on by the account service",
    start: at("12:00:00"),
    relay: true,
    steps: [
      save({ schedule: { type: "webhook", maxDeliveryAgeMinutes: 60 } }),
      { op: "link", base: service16 },
      save({ schedule: { type: "webhook", maxDeliveryAgeMinutes: 60 } }),
      hook(pr(1), at("12:01:00"), relayed("a", at("11:30:00"))),
      hook(pr(1), at("12:01:05"), relayed("a", at("11:30:00"))),
      hook(pr(2), at("12:02:00"), relayed("b", at("11:01:59"))),
      hook(pr(2), at("12:02:01"), relayed("b", at("11:01:59"))),
      hook(pr(3), at("12:03:00"), relayed("c", at("11:03:00"))),
      // Never later than now, and now when it is no time.
      hook(pr(4), at("12:04:00"), relayed("d", at("13:00:00"))),
      hook(pr(5), at("12:05:00"), relayed("e", "yesterday")),
      hook(pr(6), at("12:06:00")),
      { op: "setEnabled", enabled: false },
      hook(pr(7), at("12:07:00"), relayed("f", at("12:06:30"))),
      { op: "link", base: null },
      { op: "setEnabled", enabled: true },
      hook(pr(7), at("12:07:30"), relayed("f", at("12:06:30"))),
      { op: "link", base: service16 },
      { op: "setEnabled", enabled: true },
      { op: "rotate" },
      // It did not start, so the service may send it again.
      hook(pr(8), at("12:08:00"), { ...relayed("g", at("12:07:50")), launch: { error: "No provider is signed in." } }),
      hook(pr(8), at("12:08:30"), relayed("g", at("12:07:50"))),
      hook("x".repeat(120001), at("12:09:00"), { ...relayed("h", at("12:08:50")), headers: {} }),
      hook("x".repeat(120001), at("12:09:10"), { ...relayed("h", at("12:08:50")), headers: {} }),
      list(true),
      // Remembered for two days, which is longer than the service holds one.
      save({}, "2026-05-03T12:10:00.000Z"),
      hook(pr(1), "2026-05-03T12:11:00.000Z", relayed("a", at("11:30:00"))),
      hook(pr(9), "2026-05-03T12:12:00.000Z", relayed("i", at("11:30:00"))),
      hook(pr(1), "2026-05-03T12:13:00.000Z", relayed("a", at("11:30:00"))),
      { op: "delete" },
      hook(pr(1), "2026-05-03T12:14:00.000Z", relayed("j", at("11:30:00"))),
    ],
  },
  {
    name: "passed on, checked and gathered",
    start: at("13:00:00"),
    relay: true,
    steps: [
      save({ schedule: { type: "webhook", maxDeliveryAgeMinutes: 60, signature: { ...signed, secret: "hush" }, filters: [{ path: "body.action", op: "notEquals", value: "closed" }], dedupe: { replayKey: "{{headers.x-delivery}}", coalesceKey: "{{body.pull_request.url}}", coalesceWindowSeconds: 30 } } }),
      hook(pr(1), at("13:01:00"), { ...relayed("a", at("13:00:59")), headers: { "x-hub-signature-256": "sha256=00" } }),
      hook(pr(1), at("13:01:01"), { ...relayed("a", at("13:00:59")), headers: { "x-hub-signature-256": sign(pr(1)) } }),
      hook(pr(1), at("13:01:02"), { ...relayed("b", at("11:00:00")), headers: { "x-hub-signature-256": "sha256=00" } }),
      hook(pr(1), at("13:01:03"), { ...relayed("c", at("11:00:00")), headers: { "x-hub-signature-256": sign(pr(1)) } }),
      hook(pr(1, "closed"), at("13:02:00"), { ...relayed("d", at("13:01:59")), headers: { "x-hub-signature-256": sign(pr(1, "closed")) } }),
      hook(pr(1, "closed"), at("13:02:01"), { ...relayed("d", at("13:01:59")), headers: { "x-hub-signature-256": sign(pr(1, "closed")) } }),
      hook(pr(1), at("13:03:00"), { ...relayed("e", at("13:02:59")), headers: { "x-hub-signature-256": sign(pr(1)), "x-delivery": "1" } }),
      hook(pr(1, "edited"), at("13:03:10"), { ...relayed("f", at("13:03:09")), headers: { "x-hub-signature-256": sign(pr(1, "edited")), "x-delivery": "2" } }),
      hook(pr(1), at("13:03:11"), { ...relayed("e", at("13:02:59")), headers: { "x-hub-signature-256": sign(pr(1)), "x-delivery": "1" } }),
      hook(pr(1, "edited"), at("13:03:12"), { ...relayed("f", at("13:03:09")), headers: { "x-hub-signature-256": sign(pr(1, "edited")), "x-delivery": "2" } }),
      // The sender's own id came another way before.
      hook(pr(1), at("13:03:13"), { ...relayed("g", at("13:03:12")), headers: { "x-hub-signature-256": sign(pr(1)), "x-delivery": "1" } }),
      hook(pr(1), at("13:03:14"), { headers: { "x-hub-signature-256": sign(pr(1)), "x-delivery": "1" } }),
      // None of those gathered in a run that did not start counts as had.
      { ...dispatch(at("13:03:31")), launch: { error: "No provider is signed in." } },
      hook(pr(1, "edited"), at("13:04:00"), { ...relayed("f", at("13:03:09")), headers: { "x-hub-signature-256": sign(pr(1, "edited")), "x-delivery": "2" } }),
      dispatch(at("13:04:31")),
      hook(pr(1, "edited"), at("13:05:00"), { ...relayed("f", at("13:03:09")), headers: { "x-hub-signature-256": sign(pr(1, "edited")), "x-delivery": "2" } }),
      list(true),
    ],
  },
];

const encodeDecoded = Schema.decodeUnknownEffect(ScheduledTaskUpsertInput);
const settle = Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 200)));
const errorOf = (cause) => {
  const failure = Cause.squash(cause);
  return { error: failure.message };
};
const cut = (value) =>
  JSON.parse(
    JSON.stringify(value, (key, field) =>
      typeof field === "string" && field.length > 400 ? `${field.slice(0, 40)}…(${field.length})` : field,
    ),
  );

const run = (scenario) => {
  let pending;
  let hookBase = null;
  let reply = {};
  let calls = [];
  const layer = makeScheduledTaskServiceLayer({
    scheduler: {
      register: (name, effect) =>
        Effect.sync(() => {
          if (name === "webhook-coalescing") pending = effect;
        }),
    },
    decorateLaunch: (real) => ({
      ...real,
      launch: (input) =>
        Effect.suspend(() => {
          calls.push({ launch: { commandId: input.commandId, text: input.initialMessage.text } });
          const wanted = reply.launch ?? { thread: `thread-${calls.length}` };
          return wanted.error
            ? Effect.fail(new Error(wanted.error))
            : Effect.succeed(makeStubLaunchResult(ThreadId.make(wanted.thread), input));
        }),
    }),
    decorateThreadManagement: (real) => ({
      ...real,
      sendToThread: (input) =>
        Effect.sync(() => {
          calls.push({ send: { commandId: input.commandId, text: input.text } });
          return { delivery: "started" };
        }),
    }),
  });

  // What is drawn by chance is named by the order it shows up in: rows first,
  // then the answer.
  const ids = [];
  const tokens = [];
  const note = (list, value) => {
    if (value && !list.includes(value)) list.push(value);
  };
  const named = (value) => {
    if (typeof value === "string") {
      let text = value.replace(/webhook-data-[0-9a-f]{12}/g, "webhook-data-<frame>");
      ids.forEach((id, n) => (text = text.replaceAll(id, `delivery:#${n}`)));
      tokens.forEach((token, n) => (text = text.replaceAll(token, `<token${n}>`)));
      return text;
    }
    if (Array.isArray(value)) return value.map(named);
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, named(v)]));
    }
    return value;
  };

  return Effect.gen(function* () {
    yield* TestClock.setTime(Date.parse(scenario.start));
    const sql = yield* SqlClient.SqlClient;
    const service = yield* ScheduledTaskService.ScheduledTaskService;
    const id = base.id;
    let firstToken;
    let token;
    let deliveries = [];
    const listed = service.list();
    const steps = [];
    for (const step of scenario.steps) {
      if (step.at) yield* TestClock.setTime(Date.parse(step.at));
      calls = [];
      reply = step;
      let work;
      if (step.op === "upsert") {
        work = encodeDecoded(step.input).pipe(
          Effect.flatMap((input) => service.upsert(input)),
          Effect.tap((result) =>
            Effect.sync(() => {
              const task = result.task ?? result;
              if (task.webhook) {
                token = task.webhook.path.split("/").at(-1);
                firstToken ??= token;
              }
            }),
          ),
        );
      } else if (step.op === "hook") {
        const bodyText = typeof step.body === "string" ? step.body : JSON.stringify(step.body);
        const hookId = step.hookId ?? id;
        work = service.triggerWebhook({
          hookId,
          token: step.token === "wrong" ? "wrong" : step.token === "first" ? firstToken : (token ?? "none"),
          method: step.method ?? "POST",
          path: `/api/hooks/${encodeURIComponent(hookId)}`,
          query: step.query ?? "",
          headers: step.headers ?? { "content-type": "application/json" },
          body: new TextEncoder().encode(bodyText),
          bodyText,
          ...(step.relay ? { relayDeliveryId: step.relay.id, receivedAt: step.relay.receivedAt } : {}),
        });
      } else if (step.op === "link") {
        work = Effect.sync(() => void (hookBase = step.base));
      } else if (step.op === "rotate") {
        work = service.rotateWebhookToken({ id }).pipe(
          Effect.tap(({ task }) => Effect.sync(() => (token = task.webhook.path.split("/").at(-1)))),
        );
      } else if (step.op === "list") {
        work = service.listWebhookDeliveries({ id, acceptAnyOutcome: step.acceptAnyOutcome }).pipe(
          Effect.tap((result) => Effect.sync(() => (deliveries = result.deliveries.map((d) => d.id)))),
        );
      } else if (step.op === "get") {
        work = service.getWebhookDelivery({
          id,
          deliveryId: deliveries[step.n] ?? "delivery:none",
          acceptAnyOutcome: step.acceptAnyOutcome,
        });
      } else if (step.op === "dispatch") {
        work = pending;
      } else if (step.op === "runNow") {
        work = service.runNow({ id });
      } else if (step.op === "pause") {
        work = service.setEnabled({ id, enabled: false });
      } else if (step.op === "setEnabled") {
        work = service.setEnabled({ id, enabled: step.enabled });
      } else if (step.op === "delete") {
        work = service.delete({ id });
      }
      const answer = yield* work.pipe(
        Effect.map((value) => ({ ok: value ?? null })),
        Effect.catchCause((cause) => Effect.succeed(errorOf(cause))),
      );
      yield* settle;
      const tasks = yield* sql`SELECT enabled, schedule_json, webhook_token, webhook_secret, last_run_status, last_run_error, run_count, last_run_webhook_delivery_id FROM scheduled_tasks ORDER BY task_id`;
      const rows = yield* sql`SELECT delivery_id, received_at, method, query, headers_json, body_bytes, body_truncated, outcome, signature_verified, missing_fields_json, error, length(body) AS body_length, length(rendered_prompt) AS prompt_length FROM scheduled_task_webhook_deliveries ORDER BY received_at, rowid`;
      const windows = yield* sql`SELECT delivery_id, state, due_at, request_json, delivery_ids_json FROM scheduled_task_webhook_pending ORDER BY due_at, rowid`;
      const keys = yield* sql`SELECT replay_key, delivery_id, expires_at FROM scheduled_task_webhook_replay_keys ORDER BY expires_at, rowid`;
      // Only where the account service has a part.
      const part = {};
      if (scenario.relay) {
        part.claims = yield* sql`SELECT relay_delivery_id, task_id, seen_at FROM scheduled_task_webhook_relay_deliveries ORDER BY relay_delivery_id`;
        part.url = (answer.ok?.task ?? answer.ok)?.webhook?.url ?? null;
        part.listed = (yield* listed).tasks.map((task) => task.webhook?.url ?? null);
      }
      for (const task of tasks) note(tokens, task.webhook_token);
      for (const row of rows) note(ids, row.delivery_id);
      note(ids, answer.ok?.deliveryId);
      // A long text is cut after the names are in, so both sides cut alike.
      steps.push({
        step: cut(step),
        ...cut(named({ answer, calls, tasks, deliveries: rows, pending: windows, keys, ...part })),
      });
    }
    return { name: scenario.name, start: scenario.start, steps };
  }).pipe(
    Effect.provide(layer),
    Effect.provideService(
      ScheduledTaskService.ScheduledTaskWebhookOrigin,
      Effect.sync(() => ({ relayHookBaseUrl: hookBase })),
    ),
    provideDeterministicTestRuntime,
    Effect.scoped,
  );
};

const platform = Layer.mergeAll(NodeServices.layer, PlatformNodeCrypto.layer);
const signatures = await Effect.runPromise(verify.pipe(Effect.provide(platform)));
const service = [];
for (const scenario of scenarios) service.push(await Effect.runPromise(run(scenario)));

NodeFS.writeFileSync(
  out,
  `${JSON.stringify({ render: cases, redactions, filters, filterRequest, bigBody: bigIds, secret, payload: '{"a":1}\n', signatures, service }, null, 1)}\n`,
);
process.exit(0);
