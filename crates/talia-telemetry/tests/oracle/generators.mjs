// What upstream's `TextGenerators.listModels` answers, and what it sends to the
// model API, which is a server on this machine that answers from `replies`. Run
// through regenerate.sh, which feeds it to Node in upstream's server package;
// the argument is the file to write. `{port}` and `{closed}` stand for the ports
// of a listening and of a closed address.
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";

import * as Contracts from "@t3tools/contracts";
import * as SecretResolver from "@t3tools/secret-provider-core/server/SecretResolver";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { FetchHttpClient } from "effect/http";

const Generators = await import(`${process.cwd()}/src/textGeneration/TextGenerators.ts`);
const Settings = await import(`${process.cwd()}/src/serverSettings.ts`);

const list = (...ids) => ({
  data: ids.map((id) => (typeof id === "string" ? { id } : id)),
});
const said = (content, finish = "stop") => ({ choices: [{ finish_reason: finish, message: { content } }] });
// By the request's path: the status and body.
const replies = {
  "/open/v1/models": [
    200,
    list("zeta", "Beta", "alpha-2", "alpha-10", { id: " gpt_mini ", name: "  " }, { id: "  " }, {
      id: "gpt-4o",
      name: " Four O ",
    }, "gpt-4o"),
  ],
  "/open/v1/chat/completions": [200, said(" OK ")],
  "/long/v1/models": [200, list("only")],
  "/long/v1/chat/completions": [200, said("OK", "length")],
  "/mute/v1/models": [200, list("only")],
  "/mute/v1/chat/completions": [200, said("  ")],
  "/empty/v1/models": [200, list()],
  "/denied/v1/models": [401, { error: { message: "  Invalid API key.  " } }],
  "/gone/v1/models": [404, "nothing here"],
  "/busy/v1/models": [429, {}],
  "/broken/v1/models": [500, { error: { message: `${"a".repeat(298)}\u{1F600}tail` } }],
  "/garbled/v1/models": [200, "<html>"],
  "/nameless/v1/models": [200, { data: [{ name: "no id" }] }],
  "/moved/v1/models": [302, {}],
  "/claude/v1/models?limit=1000": [
    200,
    { data: [{ id: "claude-z", display_name: "Z" }, { id: "claude-a" }], has_more: true, last_id: "claude-a" },
  ],
  "/claude/v1/models?limit=1000&after_id=claude-a": [
    200,
    { data: [{ id: "claude-haiku-9", display_name: null }, { id: "claude-z", display_name: "Z again" }], has_more: true, last_id: "claude-a" },
  ],
  "/claude/v1/messages": [
    200,
    { stop_reason: "end_turn", content: [{ type: "thinking" }, { type: "text", text: "OK" }] },
  ],
};

let received = [];
const server = createServer((request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", () => {
    received.push({
      method: request.method,
      path: request.url,
      type: request.method === "POST" ? request.headers["content-type"] : null,
      authorization: request.headers.authorization ?? null,
      key: request.headers["x-api-key"] ?? null,
      version: request.headers["anthropic-version"] ?? null,
      body: Buffer.concat(parts).toString(),
    });
    const [status, body] = replies[request.url] ?? [418, {}];
    response
      .writeHead(status, status === 302 ? { location: "/open/v1/models" } : {})
      .end(typeof body === "string" ? body : JSON.stringify(body));
  });
});
const listen = (at) => new Promise((done) => at.listen(0, "127.0.0.1", () => done(at.address().port)));
const port = await listen(server);
const spare = createServer();
const closed = await listen(spare);
await new Promise((done) => spare.close(done));
const fill = (value) =>
  JSON.parse(JSON.stringify(value).replaceAll("{port}", String(port)).replaceAll("{closed}", String(closed)));
const blank = (value) =>
  JSON.parse(JSON.stringify(value).replaceAll(String(port), "{port}").replaceAll(String(closed), "{closed}"));

const at = (name) => `http://127.0.0.1:{port}/${name}/v1/`;
const config = (name, more = {}) => ({
  kind: "openaiCompatible",
  baseUrl: at(name),
  apiKey: "",
  enabled: true,
  ...more,
});
const textGenerators = {
  open: config("open", { apiKey: "sk-saved", label: "Mine" }),
  claude: config("claude", { kind: "anthropic", apiKey: "sk-ant" }),
  named: config("denied", { label: "Their API" }),
  secret: config("open", { apiKey: { type: "secret", provider: "vault", reference: "key" } }),
};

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

const run = async (input) => {
  received = [];
  const answer = await Effect.runPromise(
    generators.listModels(fill(input)).pipe(
      Effect.map((success) => ({
        success: Schema.encodeUnknownSync(Schema.toCodecJson(Contracts.ListTextGeneratorModelsResult))(success),
      })),
      Effect.catch((error) =>
        Effect.succeed({
          failure: Schema.encodeUnknownSync(Schema.toCodecJson(Contracts.TextGeneratorError))(error),
        }),
      ),
    ),
  );
  return { input, answer: blank(answer), received: blank(received) };
};

const cases = [];
for (const input of [
  { id: "open" },
  // Kept: nothing is asked.
  { id: "open" },
  { id: "open", refresh: true },
  { id: "open", config: config("open", { apiKey: "\u2022\u2022\u2022\u2022\u2022\u2022" }) },
  { id: "open", config: config("claude", { apiKey: "\u2022\u2022\u2022\u2022\u2022\u2022" }) },
  { id: "new", config: config("open", { apiKey: "sk-new" }) },
  { id: "open", test: true },
  { id: "open", test: true, model: "zeta" },
  { id: "new", config: config("long"), test: true },
  { id: "new", config: config("mute"), test: true },
  { id: "new", config: config("empty"), test: true },
  { id: "new", config: config("empty") },
  { id: "named" },
  { id: "new", config: config("denied") },
  { id: "new", config: config("gone") },
  { id: "new", config: config("busy") },
  { id: "new", config: config("broken", { label: "Broken" }) },
  { id: "new", config: config("garbled", { label: "Garbled" }) },
  { id: "new", config: config("nameless", { label: "Nameless" }) },
  { id: "new", config: config("moved", { label: "Moved" }) },
  { id: "new", config: { ...config("open"), baseUrl: "http://127.0.0.1:{closed}/v1" } },
  { id: "new", config: { ...config("open", { label: "Named" }), baseUrl: "http://u:p@127.0.0.1:{port}/open/v1" } },
  { id: "claude" },
  { id: "claude", test: true },
  { id: "secret" },
  { id: "nothing" },
]) {
  cases.push(await run(input));
}
server.closeAllConnections();
server.close();
writeFileSync(process.argv[2], `${JSON.stringify({ textGenerators, replies, cases }, null, 1)}\n`);
