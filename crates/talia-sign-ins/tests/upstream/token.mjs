// Records what goes over the socket on which upstream's server gives `codex`
// the token of an account that the server keeps: what the command asks and does
// with each answer (`cli/managedChatGptToken.ts`), what the server answers each
// request (`CodexManagedTokenBroker.ts`), and what `codex` is started with
// (`CodexManagedRuntime.ts`). `tests/it/token.rs` does the same.
import * as NodeFS from "node:fs";
import * as NodeNet from "node:net";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { CodexSettings, EnvironmentId, ProviderInstanceId } from "@t3tools/contracts";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { FetchHttpClient } from "effect/http";

import * as ServerSecretStore from "./src/auth/ServerSecretStore.ts";
import { runManagedChatGptTokenCli } from "./src/cli/managedChatGptToken.ts";
import * as ServerConfig from "./src/config.ts";
import * as ServerEnvironment from "./src/environment/ServerEnvironment.ts";
import * as CodexInstallation from "./src/provider/CodexInstallation.ts";
import { makeCodexManagedRuntime } from "./src/provider/CodexManagedRuntime.ts";
import * as Broker from "./src/provider/CodexManagedTokenBroker.ts";
import { codexAppServerArgs } from "./src/provider/codexLaunchArgs.ts";

const [out] = process.argv.slice(2);
const folder = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "s"));
const environment = "6f0a5a1e-0000-4000-8000-000000000001";
const key = "0123456789abcdef".repeat(4);

// The command.
const run = async (args) => {
  const said = { stdout: "", stderr: "" };
  const real = {};
  for (const name of ["stdout", "stderr"]) {
    real[name] = process[name].write;
    process[name].write = (text) => {
      said[name] += text;
      return true;
    };
  }
  process.exitCode = 0;
  try {
    await runManagedChatGptTokenCli(args);
  } finally {
    for (const name of ["stdout", "stderr"]) process[name].write = real[name];
  }
  const code = process.exitCode;
  process.exitCode = 0;
  return { ...said, code };
};
const commands = [];
for (const [index, answer] of [
  ['{"token":"a.b-c_d"}\n'],
  ['{"tok', 'en":"a.b-c_d"}', "\n"],
  [' {"token": "\\u0061\\n"} \n'],
  ['{"token":"abc"}'],
  ['{"token":"abc"}\n\n'],
  ['{"token":"abc"}\n{"token":"def"}\n'],
  ['{"token":"abc","more":1}\n'],
  ['{"token":""}\n'],
  ['{"token":7}\n'],
  ["{}\n"],
  ["abc\n"],
  ["\n"],
  [],
  // As long as an answer may be, and longer.
  [["a", 65_536 - 13]],
  [["a", 65_536 - 12]],
].entries()) {
  const texts = answer.map((part) =>
    typeof part === "string" ? part : `{"token":"${part[0].repeat(part[1])}"}\n`,
  );
  let asked = "";
  const server = NodeNet.createServer((socket) => {
    socket.on("error", () => {});
    socket.once("data", async (data) => {
      asked += data;
      for (const text of texts) await new Promise((done) => socket.write(text, done));
      socket.end();
    });
  });
  const endpoint = NodePath.join(folder, `${index}`);
  await new Promise((done) => server.listen(endpoint, done));
  const result = await run([endpoint, "codex-work", environment, key]);
  await new Promise((done) => server.close(done));
  const { stdout } = result;
  const long = stdout.length > 100 ? { stdout: ["a", stdout.length] } : {};
  commands.push({ answer, asked, ...result, ...long });
}
const refused = [];
for (const args of [
  ["$GONE", "codex-work", environment, key],
  [],
  ["$GONE", "codex-work", environment],
  ["", "codex-work", environment, key],
  ["$GONE", "codex-work", environment, key.toUpperCase()],
]) {
  const gone = NodePath.join(folder, "gone");
  refused.push({ args, ...(await run(args.map((arg) => arg.replace("$GONE", gone)))) });
}

// The server.
const token = "kept-access";
const credentials = {
  clientId: "oaiapp_test",
  accessToken: token,
  refreshToken: "kept-refresh",
  expiresAt: 4_102_444_800_000,
  earliestRefreshAt: null,
  scopes: ["chatgpt.tokens.use.direct"],
  subject: "user-1",
  email: null,
};
const secrets = {
  // The login is the same for each instance.
  get: (name) =>
    Effect.succeed(
      name.includes("registration")
        ? Option.none()
        : Option.some(new TextEncoder().encode(JSON.stringify(credentials))),
    ),
  set: () => Effect.void,
  remove: () => Effect.void,
};
const identity = { getEnvironmentId: Effect.succeed(EnvironmentId.make(environment)) };
const ask = (endpoint, parts, ends) =>
  new Promise((resolve) => {
    let answer = "";
    const socket = NodeNet.createConnection({ path: endpoint, allowHalfOpen: true });
    socket.on("error", () => {});
    socket.on("data", (data) => (answer += data));
    socket.on("close", () => resolve(answer));
    socket.on("end", () => socket.destroy());
    socket.on("connect", async () => {
      for (const part of parts) {
        await new Promise((done) => socket.write(part, done));
        await new Promise((done) => setTimeout(done, 20));
      }
      if (ends) socket.end();
    });
  });
const installed = (path) => ({
  acquire: () => Effect.succeed({ executablePath: path, source: "managed", version: "0.156.1" }),
});

const { requests, launches } = await Effect.gen(function* () {
  const broker = yield* Broker.CodexManagedTokenBroker;
  const endpoint = yield* broker.endpoint;

  // Each launch as `codex` gets it.
  const { stateDir } = yield* ServerConfig.ServerConfig;
  const shared = NodePath.join(folder, "shared");
  NodeFS.mkdirSync(shared);
  const launches = [];
  let profile;
  for (const [id, program, config, env] of [
    ["codex", "/opt/talia", { homePath: "$SHARED" }, {}],
    ["codex-work", "/opt/talia", { homePath: "$SHARED" }, {}],
    [
      "codex-work",
      '/opt/a "b" $c `d`\\e/talia',
      { homePath: "$SHARED", shadowHomePath: "$ROOT/own", launchArgs: "--search", binaryPath: "/x" },
      {
        CODEX_HOME: "/elsewhere",
        CODEX_SQLITE_HOME: "/databases",
        ACCESS_TOKEN: "a",
        OPENAI_API_KEY: "b",
        OPENAI_BASE_URL: "c",
        T3CODE_CODEX_LAUNCH_ARGS: "--search",
        OPENAI_ORGANIZATION: "d",
      },
    ],
  ]) {
    const real = (text) => text.replace("$SHARED", shared).replace("$ROOT", folder);
    const decoded = Object.fromEntries(
      Object.entries(config).map(([name, value]) => [name, real(value)]),
    );
    const runtime = yield* makeCodexManagedRuntime({
      instanceId: ProviderInstanceId.make(id),
      enabled: true,
      config: Schema.decodeSync(CodexSettings)({ setupMode: "managed", ...decoded }),
      environment: env,
    }).pipe(
      Effect.provideService(CodexInstallation.CodexInstallation, installed("/opt/codex")),
      Effect.provideService(HostProcess.ExecutablePath, program),
      Effect.provideService(HostProcess.IsExecutable, true),
    );
    const effective = yield* runtime.resolve;
    profile = effective.revision;
    const hide = (value) =>
      JSON.parse(
        JSON.stringify(value)
          .replaceAll(endpoint, "$ENDPOINT")
          .replaceAll(stateDir, "$STATE")
          .replaceAll(shared, "$SHARED")
          .replaceAll(folder, "$ROOT"),
      );
    launches.push(
      hide({
        id,
        program,
        config,
        env,
        binary: effective.config.binaryPath,
        args: codexAppServerArgs(effective.config.launchArgs),
        environment: effective.environment,
      }),
    );
  }

  const good = { version: 1, instanceId: "codex-work", environmentId: environment, profileKey: profile };
  const line = (fields) => `${JSON.stringify({ ...good, ...fields })}\n`;
  const long = 1024 - Buffer.byteLength(line({}));
  const cases = [
    ["a request", [line({})]],
    ["in parts", [line({}).slice(0, 30), line({}).slice(30)]],
    ["without its end", [line({}).trim()], true],
    ["nothing", [], true],
    ["two at once", [line({}) + line({})]],
    ["as long as it may be", [" ".repeat(long) + line({})]],
    ["too long", [" ".repeat(long + 1) + line({})]],
    ["not JSON", ["token\n"]],
    ["another version", [line({ version: 2 })]],
    ["no version", [line({ version: undefined })]],
    ["something more", [line({ more: 1 })]],
    ["another server", [line({ environmentId: "6f0a5a1e-0000-4000-8000-000000000002" })]],
    ["another sign-in", [line({ profileKey: key })]],
    ["not a sign-in", [line({ profileKey: "abc" })]],
    ["no instance", [line({ instanceId: "" })]],
    ["not an instance", [line({ instanceId: "../codex" })]],
  ];
  const requests = [];
  for (const [name, parts, ends = false] of cases) {
    const answer = yield* Effect.promise(() => ask(endpoint, parts, ends));
    requests.push({ name, parts, ends, answer });
  }
  return { requests, launches };
}).pipe(
  Effect.scoped,
  Effect.provide(Broker.layer),
  Effect.provideService(ServerSecretStore.ServerSecretStore, secrets),
  Effect.provideService(ServerEnvironment.ServerEnvironmentIdentity, identity),
  Effect.provide(
    ServerConfig.layerTest(folder, { prefix: "talia-token-" }).pipe(
      Layer.provideMerge(
        Layer.mergeAll(NodeServices.layer, NodeCrypto.layer, FetchHttpClient.layer),
      ),
    ),
  ),
  Effect.runPromise,
);
NodeFS.rmSync(folder, { recursive: true, force: true });
NodeFS.writeFileSync(
  out,
  `${JSON.stringify({ environment, key, credentials, commands, refused, requests, launches }, null, 1)}\n`,
);
