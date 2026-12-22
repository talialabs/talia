// What a text generator of upstream writes (`TextGenerators.runner`) and what
// it sends to the model API, which is a server on this machine that answers from
// `replies`. Run through regenerate.sh, which feeds it to Node in upstream's
// server package; the argument is the file to write. `{port}` stands for the
// port of that server.
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";

import * as SecretResolver from "@t3tools/secret-provider-core/server/SecretResolver";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { FetchHttpClient } from "effect/http";

const Generators = await import(`${process.cwd()}/src/textGeneration/TextGenerators.ts`);
const Settings = await import(`${process.cwd()}/src/serverSettings.ts`);

const config = (name, more = {}) => ({
  kind: "openaiCompatible",
  baseUrl: `http://127.0.0.1:{port}/${name}/v1`,
  apiKey: "sk-test",
  enabled: true,
  ...more,
});
const said = (content, finish = "stop") => [200, { choices: [{ finish_reason: finish, message: { content } }] }];
// One generator for each way a reply can turn out: its settings and the reply.
const ways = {
  fenced: [config("fenced", { label: "Mine" }), said('Sure:\n```json\n{"title":"Fix the \u00e9t\u00e9 bug","needsRefinement":true,"extra":1}\n```')],
  claude: [
    config("claude", { kind: "anthropic" }),
    [200, { stop_reason: "end_turn", content: [{ type: "thinking" }, { type: "text", text: '{"branch":' }, { type: "text", text: '"fix-x"}' }] }],
  ],
  plain: [config("plain"), said('  {"title":"A title"}  ')],
  typed: [config("typed"), said('{"title":"A title","needsRefinement":"yes"}')],
  commit: [config("commit"), said('{"subject":"Add x","body":""}')],
  branched: [config("branched"), said('{"subject":"Add x","body":"Why.","branch":"add-x"}')],
  pull: [config("pull"), said('{"title":"Add x","body":"- x"}')],
  cleaned: [config("cleaned"), said('{"transcription":"hello there"}')],
  prose: [config("prose"), said("I cannot help with that.")],
  missing: [config("missing"), said('{"subject":"Add x"}')],
  nulled: [config("nulled"), said('{"subject":"Add x","body":null}')],
  listed: [config("listed"), said('[{"branch":"x"}]')],
  long: [config("long"), said('{"branch":"x"}', "length")],
  mute: [config("mute"), said("   ")],
  maxed: [config("maxed", { kind: "anthropic" }), [200, { stop_reason: "max_tokens", content: [{ type: "text", text: "{}" }] }]],
  denied: [config("denied"), [401, { error: { message: "Invalid API key." } }]],
  moved: [config("moved", { label: "Moved" }), [302, {}]],
  off: [config("off", { enabled: false, label: "Resting" }), said('{"branch":"x"}')],
  unnamed: [config("unnamed", { enabled: false }), said('{"branch":"x"}')],
  secret: [config("secret", { apiKey: { type: "secret", provider: "vault", reference: "key" } }), said('{"branch":"x"}')],
};
const textGenerators = Object.fromEntries(Object.entries(ways).map(([name, [settings]]) => [name, settings]));
const replies = Object.fromEntries(
  Object.entries(ways).map(([name, [settings, reply]]) => [
    `/${name}/v1/${settings.kind === "anthropic" ? "messages" : "chat/completions"}`,
    reply,
  ]),
);

let received = [];
const server = createServer((request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", () => {
    received.push({
      method: request.method,
      path: request.url,
      type: request.headers["content-type"] ?? null,
      authorization: request.headers.authorization ?? null,
      key: request.headers["x-api-key"] ?? null,
      version: request.headers["anthropic-version"] ?? null,
      body: Buffer.concat(parts).toString(),
    });
    const [status, body] = replies[request.url] ?? [418, {}];
    response
      .writeHead(status, status === 302 ? { location: "/plain/v1/chat/completions" } : {})
      .end(JSON.stringify(body));
  });
});
const port = await new Promise((done) => server.listen(0, "127.0.0.1", () => done(server.address().port)));
const fill = (value) => JSON.parse(JSON.stringify(value).replaceAll("{port}", String(port)));
const blank = (value) => JSON.parse(JSON.stringify(value).replaceAll(String(port), "{port}"));

const secrets = {
  read: (references) => Effect.succeed(references.map(() => undefined)),
  label: (provider) => Effect.succeed(provider),
};
const generators = await Effect.runPromise(
  Generators.make.pipe(
    Effect.provideService(Settings.ServerSettingsService, {
      getSettings: Effect.sync(() => ({ textGenerators: fill(textGenerators) })),
    }),
    Effect.provideService(SecretResolver.SecretResolver, secrets),
    Effect.provide(FetchHttpClient.layer),
  ),
);

const { String: text, Boolean: flag } = Schema;
const schemas = {
  title: Schema.Struct({
    title: text,
    needsRefinement: flag.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  }),
  branch: Schema.Struct({ branch: text }),
  commit: Schema.Struct({ subject: text, body: text }),
  commitAndBranch: Schema.Struct({ subject: text, body: text, branch: text }),
  pullRequest: Schema.Struct({ title: text, body: text }),
  cleaned: Schema.Struct({ transcription: text }),
};
const prompt = 'Line one\nLine "two" \u2014 \u00e9 \u2028 \u0007 \\ end';

const run = async ([id, schema]) => {
  received = [];
  const runner = await Effect.runPromise(generators.runner(id));
  if (runner === undefined) return { id, schema, answer: { none: true }, received };
  const answer = await Effect.runPromise(
    runner({
      operation: "generateBranchName",
      cwd: "/nowhere",
      prompt,
      outputSchema: schemas[schema],
      modelSelection: { instanceId: id, model: "small-1" },
    }).pipe(
      Effect.map((success) => ({ success })),
      Effect.catch((error) => Effect.succeed({ failure: error.detail })),
    ),
  );
  return { id, schema, answer: blank(answer), received: blank(received) };
};

const cases = [];
for (const one of [
  ["fenced", "title"],
  ["claude", "branch"],
  ["plain", "title"],
  ["typed", "title"],
  ["commit", "commit"],
  ["branched", "commitAndBranch"],
  ["pull", "pullRequest"],
  ["cleaned", "cleaned"],
  ["prose", "branch"],
  ["missing", "commit"],
  ["nulled", "commit"],
  ["listed", "branch"],
  ["long", "branch"],
  ["mute", "branch"],
  ["maxed", "branch"],
  ["denied", "branch"],
  ["moved", "branch"],
  ["off", "branch"],
  ["unnamed", "branch"],
  ["secret", "branch"],
  ["codex", "branch"],
]) {
  cases.push(await run(one));
}
server.closeAllConnections();
server.close();
writeFileSync(process.argv[2], `${JSON.stringify({ textGenerators, replies, prompt, cases }, null, 1)}\n`);
