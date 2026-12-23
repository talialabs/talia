// Runs upstream's adapter, with its real query runner and the real SDK, against
// fake-claude.mjs, and records into tests/fixtures/session-init.json which folders
// it reports to `onSessionInit`, and after which turn.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { adapters, bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const FileSystem = await bare("effect/FileSystem");
const Layer = await bare("effect/Layer");
const Path = await bare("effect/Path");
const Schema = await bare("effect/Schema");
const SecureRandom = await bare("effect/crypto/SecureRandom");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const HostProcess = await bare("@t3tools/shared/HostProcess");
const IdAllocator = await bare("@t3tools/provider-core/server/IdAllocator");
const Loggers = await bare("@t3tools/provider-core/server/ProviderEventLoggers");
const Harness = await load("packages/provider-testing/src/adapterHarness.ts");
const { ClaudeSettings } = await bare("@t3tools/contracts");
const PortScanner = await load("apps/server/src/preview/PortScanner.ts");
const Home = await load("apps/server/src/provider/Drivers/ClaudeHome.ts");
const Adapter = await load(`${adapters}/ClaudeAdapter.ts`);

const fake = fileURLToPath(new URL("./fake-claude.mjs", import.meta.url));
const runner = Adapter.makeLayerQueryRunner().pipe(
  Layer.provide(PortScanner.layerTest),
  Layer.provide(
    Layer.succeed(Loggers.ProviderEventLoggers, { native: undefined, canonical: undefined }),
  ),
  Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

const init = {
  type: "system",
  subtype: "init",
  cwd: "/work",
  model: "claude-sonnet-4-6",
  tools: [],
  mcp_servers: [],
  permissionMode: "bypassPermissions",
  slash_commands: [],
  claude_code_version: "2.1.353",
  uuid: "00000000-0000-4000-8000-000000000001",
};
const result = {
  type: "result",
  subtype: "success",
  uuid: "00000000-0000-4000-8000-000000000002",
  is_error: false,
  duration_ms: 1,
  duration_api_ms: 1,
  num_turns: 1,
  result: "",
  stop_reason: "end_turn",
  total_cost_usd: 0,
  usage: { input_tokens: 1, output_tokens: 1 },
  modelUsage: {},
  permission_denials: [],
};
const answer = [init, result];

// `turns` are the folder and policy of each turn; `processes` how many prompts
// each CLI process answers. A `cwd` of null is a thread without a folder.
const cases = [
  { name: "once a process", turns: [{}, {}], processes: [2] },
  { name: "said twice in one turn", turns: [{}], processes: [1], messages: [init, init, result] },
  { name: "no folder", policy: { cwd: null }, turns: [{}], processes: [1] },
  // The CLI ends by itself after the turn, so the next one starts it again.
  { name: "another process", turns: [{}, {}], processes: [1, 1], ends: true },
  { name: "another folder", turns: [{}, { cwd: "other" }], processes: [2] },
];

const play = (scenario, dir) =>
  Effect.gen(function* () {
    const settings = Schema.decodeSync(ClaudeSettings)({ binaryPath: fake });
    const environment = yield* Home.mergeClaudeProcessEnvironment(settings, undefined, {
      PATH: process.env.PATH,
      HOME: path.join(dir, "home"),
      TALIA_FAKE_DIR: dir,
    }).pipe(Effect.flatMap((merged) => Home.makeClaudeEnvironment(settings, merged)));
    const reported = [];
    const adapter = yield* Adapter.makeClaudeAdapter({
      instanceId: Adapter.CLAUDE_DEFAULT_INSTANCE_ID,
      settings,
      environment,
      attachmentsDir: path.join(dir, "attachments"),
      fileSystem: yield* FileSystem.FileSystem,
      path: yield* Path.Path,
      random: yield* SecureRandom.SecureRandom,
      idAllocator: yield* IdAllocator.IdAllocatorV2,
      queryRunner: yield* Adapter.ClaudeAgentSdkQueryRunner,
      continuationRequests: { offer: () => Effect.void },
      onSessionInit: (cwd) => Effect.sync(() => reported.push(path.relative(dir, cwd))),
    });
    const policy = (part) => {
      const { cwd = "work", ...rest } = part;
      return { ...rest, cwd: cwd === null ? null : path.join(dir, cwd) };
    };
    const harness = yield* Harness.open(adapter, {
      threadId: "thread-1",
      providerSessionId: "session-1",
      modelSelection: { instanceId: Adapter.CLAUDE_DEFAULT_INSTANCE_ID, model: "claude-sonnet-4-6" },
      runtimePolicy: policy(scenario.policy ?? {}),
    });
    const thread = yield* harness.ensureThread({ title: "Init" });
    const after = [];
    for (const [at, turn] of scenario.turns.entries()) {
      const n = at + 1;
      yield* thread.turn("Hello", {
        runOrdinal: n,
        attemptId: `attempt-${n}`,
        runId: `run-${n}`,
        rootNodeId: `node-${n}`,
        messageId: `message-${n}`,
        ...(Object.keys(turn).length > 0 && {
          runtimePolicy: policy({ ...scenario.policy, ...turn }),
        }),
      });
      after.push([...reported]);
      // Upstream has to see that the process is gone before the next turn.
      if (scenario.ends) yield* Effect.sleep("1 second");
    }
    return after;
  }).pipe(Effect.scoped);

const run = async (scenario) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "talia-init-"));
  try {
    for (const name of ["home", "work", "other", "attachments"]) {
      fs.mkdirSync(path.join(dir, name));
    }
    const messages = scenario.messages ?? answer;
    const steps = scenario.ends ? [...messages, { sleep: 200 }, { exit: 0 }] : messages;
    fs.writeFileSync(
      path.join(dir, "play.json"),
      JSON.stringify(scenario.processes.map((prompts) => Array(prompts).fill(steps))),
    );
    const program = play(scenario, dir).pipe(
      Effect.provide(Layer.mergeAll(runner, Harness.testLayer(), NodeServices.layer)),
      Effect.provideService(HostProcess.Environment, {
        PATH: process.env.PATH,
        HOME: path.join(dir, "home"),
      }),
      Effect.timeout("60 seconds"),
    );
    const reported = await Effect.runPromise(program);
    const processes = fs.readdirSync(dir).filter((name) => /^run-\d+\.json$/.test(name)).length;
    if (processes !== scenario.processes.length) {
      throw new Error(`${scenario.name}: ${processes} processes`);
    }
    return { ...scenario, messages: messages.map((message) => message.type), reported };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
};

const cached = [];
for (const scenario of cases) cached.push(await run(scenario));
fs.writeFileSync(
  path.join(crate, "tests/fixtures/session-init.json"),
  `${JSON.stringify(cached, null, 2)}\n`,
);
process.exit(0);
