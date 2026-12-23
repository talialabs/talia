// Writes tests/fixtures/texts2.json: what upstream asks of an OpenCode 2 server
// for a title, a branch name or a commit or pull request text, and what it makes
// of what the server says. Each case is a scripted server: upstream's own
// client and text generation run against it, and every request is recorded.
import * as fs from "node:fs";
import { createServer } from "node:http";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, exposing, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Fiber = await bare("effect/Fiber");
const Layer = await bare("effect/Layer");
const TestClock = await bare("effect/testing/TestClock");
const FetchHttpClient = await bare("effect/http/FetchHttpClient");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const base = "packages/provider-opencode/src/server/v2/";
exposing(`${base}textGeneration.ts`, ["failedExecutionDetail"]);
const Client = await load(`${base}OpenCode2Client.ts`);
const Server = await load(`${base}OpenCode2Server.ts`);
const texts = await load(`${base}textGeneration.ts`);
const ProviderHost = await load("packages/provider-core/src/server/ProviderHost.ts");

const SESSION = "ses_text";
const PASSWORD = "parity-password";
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "texts2-"));
fs.writeFileSync(path.join(dir, "shot"), "not looked into");

let events = 0;
/** An event as OpenCode sends it. */
const event = (type, data, durable = true) => {
  events += 1;
  return {
    id: `evt_${String(events).padStart(4, "0")}`,
    created: 1_767_225_600_000,
    type,
    data,
    ...(durable ? { durable: { aggregateID: data.sessionID, seq: events, version: 1 } } : {}),
  };
};
const mine = (type, data = {}, durable) => event(type, { sessionID: SESSION, ...data }, durable);
const text = (words, assistantMessageID = "msg_a", ordinal = 0) =>
  mine("session.text.ended", { assistantMessageID, ordinal, text: words });
const succeeded = () => mine("session.execution.succeeded");
const failed = (error) => mine("session.execution.failed", { error: { message: "secret words of the provider", ...error } });

const title = '{"title":"Add dark mode","needsRefinement":false}';
const slug = (model, ...options) => ({
  instanceId: "opencode",
  model,
  ...(options.length ? { options } : {}),
});
const variant = (value) => ({ id: "variant", value });

const asks = {
  title: (selection, extra) => [
    "generateThreadTitle",
    { cwd: "/work/a b", message: "Add a dark mode", modelSelection: selection, ...extra },
  ],
  branch: (selection, extra) => [
    "generateBranchName",
    { cwd: "/work", message: "Add a dark mode", modelSelection: selection, ...extra },
  ],
  commit: (selection) => [
    "generateCommitMessage",
    { cwd: "/work", branch: "main", stagedSummary: "a.txt", stagedPatch: "+a", modelSelection: selection },
  ],
  pr: (selection) => [
    "generatePrContent",
    {
      cwd: "/work",
      baseBranch: "main",
      headBranch: "dark",
      commitSummary: "Add it",
      diffSummary: "a.txt",
      diffPatch: "+a",
      modelSelection: selection,
    },
  ],
};

const image = (id, extra = {}) => ({
  type: "image",
  id,
  name: `${id}.png`,
  mimeType: "image/png",
  sizeBytes: 15,
  ...extra,
});

// What the server does once it has the prompt: events to send, `"replied"` to
// wait for the answer to a permission request, `"close"` to end the event stream.
const cases = [
  {
    name: "a title, with a permission asked and another session talking",
    ask: asks.title(slug("anthropic/claude-parity", variant("high"), { id: "agent", value: "plan" })),
    reply: title,
    script: [
      event("session.text.ended", { sessionID: "ses_other", assistantMessageID: "msg_o", ordinal: 0, text: "noise" }),
      event("session.execution.succeeded", { sessionID: "ses_other" }),
      mine("permission.asked", { id: "per_1", action: "read", resources: ["a.txt"] }),
      "replied",
      text('{"title":"first try'),
      text('{"title":"Add dark mode",'),
      text('"needsRefinement":false}', "msg_b"),
      succeeded(),
    ],
  },
  {
    name: "a branch name, the default variant, an image of a server somebody else runs",
    ask: asks.branch(slug("opencode/zen/parity", variant("t3:default")), { attachments: [image("shot")] }),
    script: [text('Sure:\n```json\n{"branch":"add-dark-mode"}\n```'), succeeded()],
  },
  {
    name: "a commit message",
    ask: asks.commit(slug("anthropic/claude-parity")),
    script: [text('{"subject":"Add dark mode","body":""}'), succeeded()],
  },
  {
    name: "a pull request text",
    ask: asks.pr(slug("anthropic/claude-parity")),
    script: [text('{"title":"Add dark mode","body":"It is dark."}'), succeeded()],
  },
  { name: "a model without a provider", ask: asks.title(slug("claude-parity")), script: [] },
  { name: "no text", ask: asks.title(slug("a/b")), script: [text("  \n "), succeeded()] },
  { name: "a text that is not the object", ask: asks.title(slug("a/b")), script: [text("No."), succeeded()] },
  {
    name: "the execution failed",
    ask: asks.title(slug("a/b")),
    script: [text(title), failed({ type: "provider.rate-limit", status: 429 })],
  },
  {
    name: "the execution was interrupted",
    ask: asks.title(slug("a/b")),
    script: [mine("session.execution.interrupted", { reason: "user" })],
  },
  {
    name: "a failed end this build cannot read",
    ask: asks.title(slug("a/b")),
    script: [mine("session.execution.failed", { error: 7 })],
  },
  {
    name: "a succeeded end this build cannot read",
    ask: asks.title(slug("a/b")),
    script: [text(title), event("session.execution.succeeded", { sessionID: SESSION, extra: 1 }, false)],
  },
  { name: "the event stream ends", ask: asks.title(slug("a/b")), script: [text(title), "close"] },
  { name: "the session cannot be created", ask: asks.title(slug("a/b")), create: 500, script: [] },
  { name: "the prompt is refused", ask: asks.title(slug("a/b")), prompt: 400, script: [] },
  { name: "it takes too long", ask: asks.title(slug("a/b")), script: [], control: "timeout" },
  { name: "nothing is heard of the server", ask: asks.title(slug("a/b")), script: [], control: "silent" },
  { name: "it is given up", ask: asks.title(slug("a/b")), script: [], control: "giveUp" },
];

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The scripted server of one case. */
function serve(it) {
  const requests = [];
  let stream;
  let replied = () => {};
  const heard = new Promise((resolve) => (replied = resolve));
  let prompted = () => {};
  const asked = new Promise((resolve) => (prompted = resolve));
  const send = (value) => stream.write(`data: ${JSON.stringify(value)}\n\n`);
  const run = async () => {
    for (const step of it.script) {
      if (step === "replied") await heard;
      else if (step === "close") {
        await sleep(30);
        stream.end();
      } else send(step);
    }
  };
  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", async () => {
      const raw = Buffer.concat(chunks).toString("utf8");
      const body = raw ? JSON.parse(raw) : undefined;
      const password = `Basic ${Buffer.from(`opencode:${PASSWORD}`).toString("base64")}`;
      if (request.headers.authorization !== password) {
        response.writeHead(401).end();
        return;
      }
      requests.push({
        method: request.method,
        path: decodeURIComponent(request.url),
        ...(body === undefined ? {} : { body }),
      });
      const json = (status, value) =>
        response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(value));
      const refused = (status) => json(status, { _tag: "InvalidRequestError", message: "scripted" });
      const none = () => response.writeHead(204).end();
      const url = request.url.split("?")[0];
      if (url === "/api/event") {
        response.writeHead(200, { "content-type": "text/event-stream" });
        stream = response;
        send(event("server.connected", {}, false));
      } else if (request.method === "POST" && url === "/api/session") {
        if (it.create) return refused(it.create);
        json(200, {
          data: {
            id: SESSION,
            projectID: "global",
            title: body.title,
            model: body.model,
            cost: 0,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            time: { created: 1, updated: 1 },
            location: body.location,
          },
        });
      } else if (url === `/api/session/${SESSION}/prompt`) {
        prompted();
        if (it.prompt) return refused(it.prompt);
        json(200, {
          data: {
            id: "msg_inbox",
            sessionID: SESSION,
            time: { created: 1 },
            type: "user",
            payload: { text: body.text },
            delivery: "steer",
          },
        });
        await sleep(30);
        await run();
      } else if (url === `/api/session/${SESSION}/permission/per_1/reply`) {
        none();
        replied();
      } else if (url === `/api/session/${SESSION}/interrupt`) {
        json(200, { interrupted: true });
      } else if (request.method === "DELETE" && url === `/api/session/${SESSION}`) {
        none();
      } else {
        json(404, { _tag: "NotFoundError", message: "no" });
      }
    });
  });
  return { server, requests, asked, beat: () => send(event("server.connected", {}, false)) };
}

/** What the model was told to say, and how upstream answers that. */
const answered = (it) => {
  const [operation, input] = it.ask;
  return Effect.gen(function* () {
    const opencode = yield* Client.make;
    const api = yield* opencode.connect({ baseUrl: it.url, password: PASSWORD });
    const connection = { ...api, url: it.url, version: "2.3.4", external: it.external };
    const generation = yield* texts.make().pipe(
      Effect.provideService(Server.OpenCode2Server, {
        withConnection: (use) => use(connection),
      }),
    );
    return yield* generation[operation](input);
  }).pipe(
    Effect.provideService(ProviderHost.ProviderHost, {
      resolveAttachmentPath: (attachment) => path.join(dir, attachment.id),
    }),
    Effect.map((value) => ({ ok: value })),
    Effect.catch((error) => Effect.succeed({ error: error.detail ?? error._tag })),
  );
};

async function record(it) {
  events = 0;
  const scripted = serve(it);
  await new Promise((resolve) => scripted.server.listen(0, "127.0.0.1", resolve));
  const url = `http://127.0.0.1:${scripted.server.address().port}`;
  const external = it.external ?? true;
  const program = answered({ ...it, url, external });
  const driven = Effect.gen(function* () {
    if (!it.control) return yield* program;
    const fiber = yield* Effect.forkChild(program);
    yield* Effect.promise(() => scripted.asked.then(() => sleep(100)));
    if (it.control === "giveUp") {
      yield* Fiber.interrupt(fiber);
      return { givenUp: true };
    }
    // In seconds, up to just past the limit. A heartbeat keeps the stream from
    // looking stuck.
    const steps = it.control === "timeout" ? [30, 30, 30, 30, 30, 29, 2] : [44, 2];
    for (const step of steps) {
      if (it.control === "timeout") scripted.beat();
      // Long enough for a request on its way to arrive before the clock moves.
      yield* Effect.promise(() => sleep(100));
      yield* TestClock.adjust(`${step} seconds`);
    }
    return yield* Fiber.join(fiber);
  });
  const services = Layer.mergeAll(FetchHttpClient.layer, NodeServices.layer);
  const outcome = await Effect.runPromise(
    driven.pipe(
      Effect.provide(it.control === "giveUp" || !it.control ? services : Layer.mergeAll(services, TestClock.layer())),
      Effect.scoped,
    ),
  );
  await sleep(100);
  scripted.server.closeAllConnections();
  scripted.server.close();
  return { outcome, requests: scripted.requests };
}

const recorded = [];
for (const it of cases) {
  const { outcome, requests } = await record(it);
  const [operation, input] = it.ask;
  recorded.push({
    name: it.name,
    operation,
    selection: input.modelSelection,
    cwd: input.cwd,
    attachments: input.attachments ?? [],
    ...(it.create ? { create: it.create } : {}),
    ...(it.prompt ? { prompt: it.prompt } : {}),
    ...(it.control ? { control: it.control } : {}),
    script: it.script,
    requests,
    outcome,
  });
}

// An image goes by its path, to a server talia started only.
const attachments = [image("shot"), image("gone"), image("shot", { mimeType: "image/bmp" }), image("shot", { type: "file" })];
const own = await record({
  ask: asks.title(slug("a/b"), { attachments }),
  external: false,
  script: [text(title), succeeded()],
});
const prompt = own.requests.find((request) => request.path.endsWith("/prompt"));
const files = prompt.body.files.map((file) => ({ ...file, uri: file.uri.replace(dir, "<dir>") }));

const errors = [
  { type: "provider.free-limit", status: 401 },
  { type: "provider.auth" },
  { type: "provider.go-access" },
  { type: "unknown", status: 401 },
  { type: "unknown", status: 403 },
  { type: "provider.rate-limit" },
  { type: "provider.go-limit" },
  { type: "provider.chatgpt-limit" },
  { type: "provider.chatgpt-workspace-limit" },
  { type: "provider.budget-limit" },
  { type: "provider.model-budget-limit" },
  { type: "unknown", status: 429 },
  { type: "provider.no-route", status: 500 },
  { type: "aborted" },
  { type: "unknown", status: 500 },
  { type: "unknown" },
];

fs.rmSync(dir, { recursive: true, force: true });
fs.writeFileSync(
  `${crate}tests/fixtures/texts2.json`,
  `${JSON.stringify(
    {
      cases: recorded,
      images: { attachments, files },
      errors: errors.map((error) => ({ error, detail: texts.failedExecutionDetail(error) })),
    },
    null,
    1,
  )}\n`,
);
process.exit(0);
